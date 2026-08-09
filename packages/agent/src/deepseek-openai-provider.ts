/**
 * DeepSeek Provider：OpenAI 兼容协议适配器（基于 openai SDK）。
 *
 * 分层（依赖倒置）：
 *   Agent / Engine → LLMClient（重试 / 错误 / 日志）
 *     → LLMProvider（本文件：协议转换，只认 core 的 LLMProvider 接口）
 *     → openai SDK（第三方，唯一被引用的外部依赖）
 *
 * 同一个 createOpenAICompatibleProvider 可覆盖 DeepSeek / Kimi / 智谱等
 * 兼容 OpenAI 协议的厂商，仅 baseURL / apiKey / models 不同。
 */

import OpenAI, { APIError } from "openai";
import type {
    ChatCompletion,
    ChatCompletionChunk,
    ChatCompletionCreateParamsNonStreaming,
    ChatCompletionCreateParamsStreaming,
    ChatCompletionAssistantMessageParam,
    ChatCompletionFunctionTool,
    ChatCompletionMessageParam,
    ChatCompletionMessageToolCall,
    ChatCompletionTool,
} from "openai/resources/chat/completions/completions";
import type {
    AgentLogger,
    LLMClient,
    LLMFinishReason,
    LLMProvider,
    LLMRequest,
    LLMResponse,
    LLMStreamChunk,
    LLMUsage,
    ProviderErrorCode,
    ProviderMessage,
    ProviderModel,
    ToolCall,
    ToolSchema,
} from "@agent-one/core";
import { ProviderError, createLLMClient } from "@agent-one/core";

export const DEEPSEEK_BASE_URL = "https://api.deepseek.com/v1";
export const DEEPSEEK_DEFAULT_MODEL = "deepseek-chat";
export const DEEPSEEK_MAX_OUTPUT_TOKENS = 8192;

export const deepseekModels: ProviderModel[] = [
    {
        id: "deepseek-chat",
        name: "DeepSeek Chat",
        capabilities: {
            supportsToolCalls: true,
            supportsStreaming: true,
            maxTokens: DEEPSEEK_MAX_OUTPUT_TOKENS,
            supportedInputTypes: ["text"],
        },
    },
    {
        id: "deepseek-reasoner",
        name: "DeepSeek Reasoner",
        capabilities: {
            supportsToolCalls: false,
            supportsStreaming: true,
            maxTokens: DEEPSEEK_MAX_OUTPUT_TOKENS,
            supportedInputTypes: ["text"],
        },
    },
];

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

        async complete(request): Promise<LLMResponse> {
            const body = toChatBody(request, defaultModel, false) as ChatCompletionCreateParamsNonStreaming;
            try {
                const completion = await getClient().chat.completions.create(body, { signal: request.signal });
                return toResponse(completion);
            } catch (error) {
                throw toProviderError(error);
            }
        },

        async *completeStream(request): AsyncIterable<LLMStreamChunk> {
            const body = toChatBody(request, defaultModel, true) as ChatCompletionCreateParamsStreaming;
            try {
                const stream = await getClient().chat.completions.create(body, { signal: request.signal });
                // 流式工具调用：按 index 累积 id / name / arguments 片段
                const pending = new Map<number, { id?: string; name?: string; args: string }>();
                for await (const chunk of stream) {
                    const choice = chunk.choices[0];
                    const delta = choice?.delta;
                    const out: LLMStreamChunk = { contentDelta: delta?.content ?? "" };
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
        ...(request.extra ?? {}),
    };
    if (stream) {
        return { ...base, stream: true } as ChatCompletionCreateParamsStreaming;
    }
    return base as ChatCompletionCreateParamsNonStreaming;
}

function toOpenAIMessages(messages: ProviderMessage[]): ChatCompletionMessageParam[] {
    return messages.map((message) => {
        switch (message.role) {
            case "system":
                return { role: "system", content: message.content };
            case "user":
                return { role: "user", content: message.content };
            case "assistant": {
                const assistant: ChatCompletionAssistantMessageParam = {
                    role: "assistant",
                    content: message.content || null,
                };
                if (message.toolCalls?.length) {
                    assistant.tool_calls = message.toolCalls.map(toOpenAIToolCall);
                }
                return assistant;
            }
            case "tool": {
                if (!message.toolCallId) {
                    throw new ProviderError("invalid_request", "Tool messages require toolCallId");
                }
                return { role: "tool", content: message.content, tool_call_id: message.toolCallId };
            }
        }
    });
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

/* ------------------------- DeepSeek 具体化 ------------------------- */

export interface DeepSeekProviderOptions {
    apiKey?: string;
    models?: ProviderModel[];
    timeoutMs?: number;
}

export function createDeepSeekProvider(options: DeepSeekProviderOptions = {}): LLMProvider {
    const apiKey = options.apiKey ?? process.env.DEEPSEEK_API_KEY;
    return createOpenAICompatibleProvider({
        id: "deepseek",
        name: "DeepSeek",
        apiKeyEnv: "DEEPSEEK_API_KEY",
        baseURL: DEEPSEEK_BASE_URL,
        defaultModel: DEEPSEEK_DEFAULT_MODEL,
        models: options.models ?? deepseekModels,
        ...(apiKey ? { apiKey } : {}),
        ...(options.timeoutMs !== undefined ? { timeoutMs: options.timeoutMs } : {}),
    });
}

/**
 * 实际的 DeepSeek Provider 实例。
 * apiKey 在模块加载时从 DEEPSEEK_API_KEY 读取；未设置时调用才抛 auth 错误。
 */
export const deepseekOpenAIProvider: LLMProvider = createDeepSeekProvider();

/** 便捷客户端：DeepSeek Provider + 统一错误 / 重试 / 日志。 */
export function createDeepSeekClient(
    options: DeepSeekProviderOptions & { logger?: AgentLogger; maxRetries?: number } = {},
): LLMClient {
    return createLLMClient({
        provider: createDeepSeekProvider(options),
        ...(options.logger ? { logger: options.logger } : {}),
        ...(options.maxRetries !== undefined ? { maxRetries: options.maxRetries } : {}),
    });
}
