/**
 * OpenAI 兼容协议适配器（基于 openai SDK）。
 *
 * 分层（依赖倒置）：
 *   Agent / Engine → LLMProxy 装饰器（重试 / 错误 / 日志，同样实现 LLMProvider）
 *     → LLMProvider（本文件：协议转换，只认 core 的 LLMProvider 接口）
 *     → openai SDK（第三方，唯一被引用的外部依赖）
 *
 * 同一个 createOpenAICompatibleProvider 可覆盖 DeepSeek / Kimi / 智谱等
 * 兼容 OpenAI 协议的厂商，仅 baseURL / apiKey / models 不同。
 * 厂商具体化（模型列表、思考模式参数等）见 ./deepseek.ts。
 */

import OpenAI, { APIError } from "openai";
import type {
    ChatCompletion,
    ChatCompletionCreateParamsNonStreaming,
    ChatCompletionCreateParamsStreaming,
    ChatCompletionAssistantMessageParam,
    ChatCompletionContentPart,
    ChatCompletionContentPartText,
    ChatCompletionFunctionTool,
    ChatCompletionMessageParam,
    ChatCompletionMessageToolCall,
    ChatCompletionTool,
} from "openai/resources/chat/completions/completions";
import type {
    AgentMessage,
    ContentPart,
    LLMFinishReason,
    LLMProvider,
    LLMRequest,
    LLMResponse,
    LLMStreamChunk,
    LLMUsage,
    MessagePart,
    ProviderErrorCode,
    ProviderModel,
    ToolCall,
    ToolSchema,
} from "@agent-one/core";
import { ProviderError } from "@agent-one/core";

export interface OpenAICompatibleConfig {
    /** 缺省从环境变量读取；未提供时调用会抛 ProviderError("auth")。 */
    apiKey?: string;
    /** 缺 key 时的提示（如 "DEEPSEEK_API_KEY"）。 */
    apiKeyEnv?: string;
    baseURL: string;
    id?: string;
    name?: string;
    defaultModel?: string;
    models?: ProviderModel[];
    timeoutMs?: number;
}

/** 通用 OpenAI 兼容 Provider：DeepSeek / Kimi / 智谱…只需不同配置。 */
export function createOpenAICompatibleProvider(config: OpenAICompatibleConfig): LLMProvider {
    let client: OpenAI | undefined;
    const getClient = (): OpenAI => {
        if (!config.apiKey) {
            throw new ProviderError(
                "auth",
                `Missing apiKey for ${config.id ?? "provider"}; set ${config.apiKeyEnv ?? "API_KEY"} or pass apiKey`,
            );
        }
        client ??= new OpenAI({ apiKey: config.apiKey, baseURL: config.baseURL, timeout: config.timeoutMs });
        return client;
    };

    const defaultModel = config.defaultModel ?? config.models?.[0]?.id;

    return {
        id: config.id ?? "openai-compatible",
        name: config.name ?? "OpenAI Compatible",
        ...(defaultModel ? { defaultModel } : {}),
        models: config.models ?? [],

        async ask(request): Promise<LLMResponse> {
            const body = toChatBody(request, defaultModel, false) as ChatCompletionCreateParamsNonStreaming;
            try {
                const completion = await getClient().chat.completions.create(body, { signal: request.signal });
                return toResponse(completion);
            } catch (error) {
                throw toProviderError(error);
            }
        },

        async *askStream(request): AsyncIterable<LLMStreamChunk> {
            const body = toChatBody(request, defaultModel, true) as ChatCompletionCreateParamsStreaming;
            try {
                const stream = await getClient().chat.completions.create(body, { signal: request.signal });
                // 流式工具调用：按 index 累积 id / name / arguments 片段
                const pending = new Map<number, { id?: string; name?: string; args: string }>();
                for await (const chunk of stream) {
                    const choice = chunk.choices[0];
                    const delta = choice?.delta;
                    const out: LLMStreamChunk = { contentDelta: delta?.content ?? "" };
                    // 思维链增量（DeepSeek v4：reasoning_content 与 content 同级返回）
                    const reasoning = (delta as { reasoning_content?: string | null } | undefined)?.reasoning_content;
                    if (reasoning) {
                        out.reasoningDelta = reasoning;
                    }
                    for (const toolCall of delta?.tool_calls ?? []) {
                        const index = toolCall.index ?? 0;
                        let entry = pending.get(index);
                        if (!entry) {
                            entry = { args: "" };
                            pending.set(index, entry);
                        }
                        if (toolCall.id) entry.id = toolCall.id;
                        if (toolCall.function?.name) entry.name = toolCall.function.name;
                        if (toolCall.function?.arguments) entry.args += toolCall.function.arguments;
                        out.toolCallDelta = {
                            ...(entry.id ? { id: entry.id } : {}),
                            ...(entry.name ? { name: entry.name } : {}),
                            arguments: parseArguments(entry.args),
                        };
                    }
                    if (choice?.finish_reason) {
                        out.finishReason = toFinishReason(choice.finish_reason);
                    }
                    if (chunk.usage) {
                        out.usage = toUsage(chunk.usage);
                    }
                    yield out;
                }
            } catch (error) {
                throw toProviderError(error);
            }
        },

        async listModels(): Promise<string[]> {
            const page = await getClient().models.list();
            return page.data.map((model) => model.id);
        },
    };
}

/* ------------------------- 协议映射（内部） ------------------------- */

function toChatBody(
    request: LLMRequest,
    defaultModel: string | undefined,
    stream: boolean,
): ChatCompletionCreateParamsNonStreaming | ChatCompletionCreateParamsStreaming {
    const base = {
        model: request.model ?? defaultModel ?? "",
        messages: toOpenAIMessages(request.messages),
        ...(request.temperature !== undefined ? { temperature: request.temperature } : {}),
        ...(request.maxTokens !== undefined ? { max_tokens: request.maxTokens } : {}),
        ...(request.tools?.length ? { tools: request.tools.map(toOpenAITool) } : {}),
        ...(request.stop?.length ? { stop: request.stop } : {}),
        // 厂商特有参数透传：DeepSeek 思考模式经 extra_body 传入（见 deepseek.ts 的 deepseekThinking）
        ...(request.extra ?? {}),
    };
    if (stream) {
        return { ...base, stream: true } as ChatCompletionCreateParamsStreaming;
    }
    return base as ChatCompletionCreateParamsNonStreaming;
}

function toOpenAIMessages(messages: AgentMessage[]): ChatCompletionMessageParam[] {
    return messages.flatMap((message): ChatCompletionMessageParam[] => {
        const calls = message.content
            .filter((part): part is Extract<MessagePart, { type: "tool-call" }> => part.type === "tool-call")
            .map((part) => part.call);
        const results = message.content
            .filter((part): part is Extract<MessagePart, { type: "tool-result" }> => part.type === "tool-result")
            .map((part) => part.result);
        const content = message.content.filter(
            (part): part is ContentPart => part.type !== "tool-call" && part.type !== "tool-result",
        );

        switch (message.role) {
            case "system": {
                // OpenAI 的 system 消息只接受文本片段
                return [{ role: "system", content: toOpenAITextParts(content) }];
            }
            case "user": {
                return [{ role: "user", content: toOpenAIContent(content) }];
            }
            case "assistant": {
                const assistant: ChatCompletionAssistantMessageParam = {
                    role: "assistant",
                    content: content.length > 0 ? toOpenAITextParts(content) : null,
                };
                if (calls.length > 0) {
                    assistant.tool_calls = calls.map(toOpenAIToolCall);
                }
                // DeepSeek v4：带 tools 的思考轮次必须原样回传 reasoning_content，否则 400。
                const reasoning = message.metadata?.reasoning;
                if (typeof reasoning === "string" && reasoning.length > 0) {
                    (assistant as ChatCompletionAssistantMessageParam & { reasoning_content?: string }).reasoning_content =
                        reasoning;
                }
                return [assistant];
            }
            case "tool": {
                if (results.length === 0) {
                    throw new ProviderError("invalid_request", "Tool messages require tool results");
                }
                // 一条 tool 消息可携带多个结果 → 展开为多条 OpenAI tool 消息
                return results.map((result) => ({
                    role: "tool" as const,
                    content: stringifyResult(result.output),
                    tool_call_id: result.callId,
                }));
            }
        }
    });
}

/** 多模态片段 → OpenAI 内容片段（text / image / audio；video / file 当前 chat 接口不支持）。 */
function toOpenAIContent(parts: ContentPart[]): ChatCompletionContentPart[] {
    return parts.map((part) => {
        switch (part.type) {
            case "text":
                return { type: "text", text: part.text };
            case "image":
                return { type: "image_url", image_url: { url: part.data } };
            case "audio":
                return {
                    type: "input_audio",
                    input_audio: { data: part.data, format: audioFormat(part.mimeType) },
                };
            case "video":
            case "file":
                throw new ProviderError(
                    "invalid_request",
                    `OpenAI-compatible chat adapter does not support "${part.type}" content; ` +
                        `check model capabilities.inputTypes before sending`,
                );
        }
    });
}

/** 只允许文本片段（system / assistant 消息）。 */
function toOpenAITextParts(parts: ContentPart[]): ChatCompletionContentPartText[] {
    return parts.map((part) => {
        if (part.type !== "text") {
            throw new ProviderError(
                "invalid_request",
                `content type "${part.type}" is not allowed in this message role`,
            );
        }
        return { type: "text", text: part.text };
    });
}

/** 工具结果序列化为 OpenAI tool 消息的字符串 content。 */
function stringifyResult(output: unknown): string {
    return typeof output === "string" ? output : JSON.stringify(output);
}

/** mimeType → OpenAI input_audio format（wav / mp3）。 */
function audioFormat(mimeType: string | undefined): "wav" | "mp3" {
    const mime = mimeType?.toLowerCase() ?? "";
    if (mime.includes("wav") || mime.includes("wave")) return "wav";
    if (mime.includes("mp3")) return "mp3";
    throw new ProviderError(
        "invalid_request",
        `unsupported audio mimeType "${mimeType ?? "(missing)"}"; expected audio/wav or audio/mpeg`,
    );
}

function toOpenAIToolCall(call: ToolCall): ChatCompletionMessageToolCall {
    return {
        id: call.id,
        type: "function",
        function: { name: call.name, arguments: JSON.stringify(call.arguments ?? {}) },
    };
}

function toOpenAITool(tool: ToolSchema): ChatCompletionTool {
    const base: ChatCompletionFunctionTool = {
        type: "function",
        function: { name: tool.name, description: tool.description },
    };
    if (tool.parameters) {
        base.function.parameters = tool.parameters;
    }
    return base;
}

function toToolCall(call: ChatCompletionMessageToolCall): ToolCall {
    if (call.type !== "function") {
        // custom tool call：DeepSeek 目前不产生，兜底映射
        return { id: call.id, name: "custom", arguments: {} };
    }
    return {
        id: call.id,
        name: call.function.name,
        arguments: parseArguments(call.function.arguments),
    };
}

function parseArguments(raw: string | undefined): Record<string, unknown> {
    if (!raw) return {};
    try {
        const parsed: unknown = JSON.parse(raw);
        return parsed && typeof parsed === "object" ? (parsed as Record<string, unknown>) : {};
    } catch {
        return {};
    }
}

function toFinishReason(reason: string | null | undefined): LLMFinishReason {
    switch (reason) {
        case "tool_calls":
            return "tool_calls";
        case "length":
            return "length";
        case "content_filter":
            return "content_filter";
        case "error":
            return "error";
        default:
            return "stop";
    }
}

function toUsage(usage: {
    prompt_tokens?: number;
    completion_tokens?: number;
    total_tokens?: number;
}): LLMUsage {
    return {
        ...(usage.prompt_tokens != null ? { promptTokens: usage.prompt_tokens } : {}),
        ...(usage.completion_tokens != null ? { completionTokens: usage.completion_tokens } : {}),
        ...(usage.total_tokens != null ? { totalTokens: usage.total_tokens } : {}),
    };
}

function toResponse(completion: ChatCompletion): LLMResponse {
    const choice = completion.choices[0];
    const response: LLMResponse = {
        id: completion.id,
        model: completion.model,
        content: choice?.message.content ?? null,
        finishReason: toFinishReason(choice?.finish_reason),
    };
    if (choice?.message.tool_calls?.length) {
        response.toolCalls = choice.message.tool_calls.map(toToolCall);
    }
    const reasoning = (choice?.message as { reasoning_content?: string | null } | undefined)?.reasoning_content;
    if (reasoning) {
        response.reasoning = reasoning;
    }
    if (completion.usage) {
        response.usage = toUsage(completion.usage);
    }
    return response;
}

function toProviderError(error: unknown): ProviderError {
    if (error instanceof ProviderError) {
        return error;
    }
    if (error instanceof APIError) {
        const status = error.status;
        const message = error.message;
        let code: ProviderErrorCode;
        let retryable = false;
        if (status === 429) {
            code = "rate_limit";
            retryable = true;
        } else if (status === 401 || status === 403) {
            code = "auth";
        } else if (status === 400 && /context|token/i.test(message)) {
            code = "context_length_exceeded";
        } else if (status === 400 || status === 404 || status === 422) {
            code = "invalid_request";
        } else if (status !== undefined && status >= 500) {
            code = "provider_unavailable";
            retryable = true;
        } else {
            code = "unknown";
        }
        return new ProviderError(code, message, { retryable, cause: error });
    }
    if (error instanceof Error) {
        const message = error.message;
        if (/timeout|ETIMEDOUT|aborted/i.test(message)) {
            return new ProviderError("timeout", message, { retryable: true, cause: error });
        }
        if (/fetch failed|ECONNREFUSED|ENOTFOUND|ENETUNREACH|network/i.test(message)) {
            return new ProviderError("network", message, { retryable: true, cause: error });
        }
        return new ProviderError("unknown", message, { cause: error });
    }
    return new ProviderError("unknown", String(error), { cause: error });
}
