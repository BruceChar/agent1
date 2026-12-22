/**
 */

import type {
    AgentMessage,
    ContentPart,
    ContentType,
    LLMFinishReason,
    LLMProvider,
    LLMRequest,
    LLMResponse,
    LLMStreamChunk,
    LLMTokenUsage,
    MessagePart,
    ProviderModel,
    ToolCall,
    ToolCallDelta,
    ToolSchema,
} from "@agent-one/core";
import { ProviderError } from "@agent-one/core";
import type {
    Api,
    AssistantMessage,
    AssistantMessageEventStream,
    Context,
    ImageContent,
    Message,
    Model,
    Models,
    ModelsApiStreamOptions,
    Usage as PiUsage,
    TextContent,
    Tool,
    TSchema,
} from "@earendil-works/pi-ai";
import { ModelsError, Type } from "@earendil-works/pi-ai";

export interface PiAiBridgeOptions {
    /** 已注册目标厂商 provider 的 Models 集合（wiring 层负责 createModels + setProvider）。 */
    models: Models;
    /** 厂商 provider id（如 "deepseek"）。 */
    providerId: string;
    /** 缺省模型 id；LLMRequest.model 缺省时使用。 */
    defaultModel?: string;
    /** 显式 apiKey（缺省由 pi-ai 从环境 / credential store 解析）。 */
    apiKey?: string;
}

/** 创建 pi-ai 桥接：返回实现 LLMProvider 契约的对象（工厂函数，无 class）。 */
export function createPiProvider(options: PiAiBridgeOptions): LLMProvider {
    const providerId = options.providerId;
    const defaultModel = options.defaultModel ?? options.models.getModels(providerId)[0]?.id;

    const providerModels: ProviderModel[] = options.models.getModels(providerId).map((model) => ({
        id: model.id,
        name: model.name,
        capabilities: {
            supportsToolCalls: true, // pi-ai 目录只收录支持工具调用的模型
            supportsStreaming: true,
            supportsReasoning: model.reasoning,
            maxInputTokens: model.contextWindow,
            maxOutputTokens: model.maxTokens,
            inputTypes: toContentTypes(model.input),
            // LLM 模型输出文本；工具调用经响应 toolCalls 字段返回，不属于内容类型
            outputTypes: ["text"],
        },
    }));

    return {
        id: providerId,
        name: options.models.getProvider(providerId)?.name ?? providerId,
        ...(defaultModel !== undefined ? { defaultModel } : {}),
        models: providerModels,
        // 原生错误统一为 ProviderError（与 ask / askStream 内部转换同源）
        errorMapper: {
            map(error: unknown): ProviderError {
                return toProviderErrorFromUnknown(error);
            },
        },

        async ask(request): Promise<LLMResponse> {
            const model = resolveModel(request);
            const context = toPiContext(request.messages, request.tools ?? [], model);
            try {
                const message = await options.models.complete(model, context, toPiOptions(request));
                if (message.stopReason === "error" || message.stopReason === "aborted") {
                    throw toProviderError(
                        message.errorMessage ?? "LLM request failed",
                        message.stopReason === "aborted",
                    );
                }
                return toResponse(message, model.id);
            } catch (error) {
                throw toProviderErrorFromUnknown(error);
            }
        },

        async *askStream(request): AsyncIterable<LLMStreamChunk> {
            const model = resolveModel(request);
            const context = toPiContext(request.messages, request.tools ?? [], model);
            let stream: AssistantMessageEventStream;
            try {
                stream = options.models.stream(model, context, toPiOptions(request));
            } catch (error) {
                throw toProviderErrorFromUnknown(error);
            }
            try {
                for await (const event of stream) {
                    switch (event.type) {
                        case "text_delta":
                            yield { contentDelta: event.delta };
                            break;
                        case "thinking_delta":
                            yield { reasoningDelta: event.delta };
                            break;
                        case "toolcall_delta": {
                            // pi-ai 的 delta 是参数的 JSON 片段（与 OpenAI arguments 增量同构）
                            const toolCallDelta: ToolCallDelta = {
                                index: event.contentIndex,
                                argumentsDelta: event.delta,
                            };
                            const block = event.partial.content[event.contentIndex];
                            if (block?.type === "toolCall") {
                                toolCallDelta.id = block.id;
                                toolCallDelta.name = block.name;
                            }
                            yield { toolCallDelta };
                            break;
                        }
                        case "toolcall_end":
                            // 完整参数已随 argumentsDelta 增量流出；此处补全 id/name 收尾
                            yield {
                                toolCallDelta: {
                                    index: event.contentIndex,
                                    id: event.toolCall.id,
                                    name: event.toolCall.name,
                                },
                            };
                            break;
                        case "done": {
                            const chunk: LLMStreamChunk = {};
                            if (event.message.responseId) {
                                chunk.responseId = event.message.responseId;
                            }
                            if (event.reason) {
                                chunk.finishReason = toFinishReason(event.reason);
                            }
                            if (event.message.usage) {
                                chunk.usage = toUsage(event.message.usage);
                            }
                            yield chunk;
                            break;
                        }
                        case "error":
                            throw toProviderError(
                                event.error.errorMessage ?? "LLM request failed",
                                event.reason === "aborted",
                            );
                        default:
                            break; // start / text_start / text_end / thinking_start / thinking_end
                    }
                }
            } catch (error) {
                throw toProviderErrorFromUnknown(error);
            }
        },

        async listModels(): Promise<string[]> {
            return options.models.getModels(providerId).map((model) => model.id);
        },
    };

    /* ------------------------- 模型解析 ------------------------- */

    function resolveModel(request: LLMRequest): Model<Api> {
        const id = request.model ?? defaultModel;
        if (!id) {
            throw new ProviderError("invalid_request", `no model specified for provider ${providerId}`);
        }
        const model = options.models.getModel(providerId, id);
        if (!model) {
            throw new ProviderError("invalid_request", `unknown model "${id}" for provider ${providerId}`);
        }
        return model;
    }

    /* ------------------------- 消息转换：AgentMessage[] → pi Context ------------------------- */

    function toPiContext(messages: AgentMessage[], tools: ToolSchema[], model: Model<Api>): Context {
        const systemParts: string[] = [];
        const piMessages: Message[] = [];
        // 工具结果需要 toolName：从 assistant 消息的 tool-call 片段建立 callId → name 索引
        const callNameById = new Map<string, string>();
        for (const message of messages) {
            if (message.role !== "assistant") continue;
            for (const part of message.content) {
                if (part.type === "tool-call") callNameById.set(part.call.id, part.call.name);
            }
        }
        for (const message of messages) {
            switch (message.role) {
                case "system": {
                    const text = message.content.map(partText).filter(Boolean).join("\n");
                    if (text) systemParts.push(text);
                    break;
                }
                case "user":
                    piMessages.push({
                        role: "user",
                        content: toPiUserContent(message.content),
                        timestamp: message.createdAt,
                    });
                    break;
                case "assistant":
                    piMessages.push(toPiAssistant(message, model));
                    break;
                case "tool":
                    piMessages.push(...toPiToolResults(message, callNameById));
                    break;
            }
        }
        const context: Context = { messages: piMessages };
        if (systemParts.length > 0) {
            context.systemPrompt = systemParts.join("\n\n");
        }
        if (tools.length > 0) {
            context.tools = tools.map(toPiTool);
        }
        return context;
    }

    function toPiUserContent(parts: MessagePart[]): (TextContent | ImageContent)[] {
        const content: (TextContent | ImageContent)[] = [];
        for (const part of parts) {
            switch (part.type) {
                case "text":
                    content.push({ type: "text", text: part.text });
                    break;
                case "image":
                    content.push({ type: "image", data: part.data, mimeType: part.mimeType ?? "image/png" });
                    break;
                case "audio":
                case "video":
                case "file":
                    throw new ProviderError(
                        "invalid_request",
                        `pi-ai bridge does not support "${part.type}" content; check model capabilities.inputTypes before sending`,
                    );
                case "tool-call":
                case "tool-result":
                    break; // user 消息里不应出现，忽略
            }
        }
        return content;
    }

    function toPiAssistant(message: AgentMessage, model: Model<Api>): AssistantMessage {
        const content: AssistantMessage["content"] = [];
        for (const part of message.content) {
            switch (part.type) {
                case "text":
                    content.push({ type: "text", text: part.text });
                    break;
                case "tool-call":
                    content.push({
                        type: "toolCall",
                        id: part.call.id,
                        name: part.call.name,
                        arguments: part.call.arguments,
                    });
                    break;
                default:
                    break; // 回放消息只关心 text / tool-call
            }
        }
        // 厂商思考内容（如 DeepSeek reasoning_content）跨轮回传：pi 据此重放 thinking 块
        const reasoning = message.metadata?.reasoning;
        if (typeof reasoning === "string" && reasoning.length > 0) {
            content.push({ type: "thinking", thinking: reasoning });
        }
        return {
            role: "assistant",
            content,
            api: model.api,
            provider: providerId,
            model: model.id,
            usage: ZERO_USAGE,
            stopReason: "stop",
            timestamp: message.createdAt,
        };
    }

    function toPiToolResults(message: AgentMessage, callNameById: Map<string, string>): Message[] {
        const results: Message[] = [];
        for (const part of message.content) {
            if (part.type !== "tool-result") continue;
            results.push({
                role: "toolResult",
                toolCallId: part.result.callId,
                toolName: callNameById.get(part.result.callId) ?? "",
                content: [{ type: "text", text: stringify(part.result.output) }],
                isError: part.result.isError ?? false,
                timestamp: message.createdAt,
            });
        }
        return results;
    }

    /* ------------------------- 工具转换：ToolSchema → pi Tool（TypeBox） ------------------------- */

    function toPiTool(schema: ToolSchema): Tool {
        return {
            name: schema.name,
            description: schema.description,
            parameters: toTypeBoxSchema(schema.parameters ?? {}),
        };
    }

    /** JSON Schema 子集（object/string/number/integer/boolean/array + properties/required/items）→ TypeBox。 */
    function toTypeBoxSchema(schema: Record<string, unknown>): TSchema {
        const description = typeof schema.description === "string" ? { description: schema.description } : {};
        switch (schema.type) {
            case "string":
                return Type.String(description);
            case "number":
                return Type.Number(description);
            case "integer":
                return Type.Integer(description);
            case "boolean":
                return Type.Boolean(description);
            case "array": {
                const items = schema.items as Record<string, unknown> | undefined;
                return Type.Array(items ? toTypeBoxSchema(items) : Type.Unknown());
            }
            case "object": {
                const properties = (schema.properties ?? {}) as Record<string, Record<string, unknown>>;
                const required = Array.isArray(schema.required)
                    ? schema.required.filter((key): key is string => typeof key === "string")
                    : [];
                const props: Record<string, TSchema> = {};
                for (const [key, propSchema] of Object.entries(properties)) {
                    const boxed = toTypeBoxSchema(propSchema);
                    props[key] = required.includes(key) ? boxed : Type.Optional(boxed);
                }
                return Type.Object(props);
            }
            default:
                return Type.Unknown();
        }
    }

    /* ------------------------- 请求选项：LLMRequest → pi options ------------------------- */

    function toPiOptions(request: LLMRequest): ModelsApiStreamOptions<Api> {
        const opts: Record<string, unknown> = {};
        if (request.signal) opts.signal = request.signal;
        if (request.temperature !== undefined) opts.temperature = request.temperature;
        if (options.apiKey) opts.apiKey = options.apiKey;
        // 厂商特有参数透传（如 reasoningEffort / thinkingBudgets / maxTokens）
        if (request.extra) Object.assign(opts, request.extra);
        return opts as ModelsApiStreamOptions<Api>;
    }

    /* ------------------------- 结果转换：pi AssistantMessage → LLMResponse ------------------------- */

    function toResponse(message: AssistantMessage, modelId: string): LLMResponse {
        const text = message.content
            .filter((block) => block.type === "text")
            .map((block) => block.text)
            .join("");
        const reasoning = message.content
            .filter((block) => block.type === "thinking")
            .map((block) => block.thinking)
            .join("");
        const toolCalls: ToolCall[] = message.content
            .filter((block) => block.type === "toolCall")
            .map((block) => ({ id: block.id, name: block.name, arguments: block.arguments }));

        // 完整内容片段（含推理）：契约约定 parts 非空时优先使用
        const parts: ContentPart[] = [];
        for (const block of message.content) {
            if (block.type === "text") {
                parts.push({ type: "text", text: block.text });
            } else if (block.type === "thinking") {
                parts.push({ type: "reasoning", text: block.thinking });
            }
        }

        const response: LLMResponse = {
            id: message.responseId ?? `pi-${message.timestamp}`,
            model: message.model || modelId,
            content: text.length > 0 ? text : null,
            finishReason: toFinishReason(message.stopReason),
        };
        if (parts.length > 0) {
            response.parts = parts;
        }
        if (toolCalls.length > 0) {
            response.toolCalls = toolCalls;
        }
        if (reasoning.length > 0) {
            response.reasoning = reasoning;
        }
        if (message.usage) {
            response.usage = toUsage(message.usage);
        }
        return response;
    }

    function toUsage(usage: PiUsage): LLMTokenUsage {
        return {
            inputTokens: usage.input,
            outputTokens: usage.output,
            cachedReadTokens: usage.cacheRead,
            reasonTokens: usage.reasoning,
            totalTokens: usage.totalTokens,
        };
    }

    /* ------------------------- 错误转换：pi 错误 → ProviderError ------------------------- */

    function toProviderErrorFromUnknown(error: unknown): ProviderError {
        if (error instanceof ProviderError) {
            return error;
        }
        if (error instanceof ModelsError) {
            const code = error.code;
            if (code === "auth" || code === "oauth") {
                return new ProviderError("auth", error.message, { cause: error });
            }
            return toProviderError(error.message, false, error);
        }
        if (error instanceof Error) {
            return toProviderError(error.message, false, error);
        }
        return new ProviderError("unknown", String(error), { cause: error });
    }

    function toProviderError(message: string, aborted: boolean, cause?: unknown): ProviderError {
        if (aborted) {
            return new ProviderError("aborted", message, { cause });
        }
        if (/rate.?limit|429/i.test(message)) {
            return new ProviderError("rate_limit", message, { retryable: true, cause });
        }
        if (/context.?length|maximum context|tokens?/i.test(message)) {
            return new ProviderError("context_length_exceeded", message, { cause });
        }
        if (/unauthorized|not configured|api[ _-]?key|401|403/i.test(message)) {
            return new ProviderError("auth", message, { cause });
        }
        if (/timeout|ETIMEDOUT/i.test(message)) {
            return new ProviderError("timeout", message, { retryable: true, cause });
        }
        if (/fetch failed|ECONNREFUSED|ENOTFOUND|ENETUNREACH|network/i.test(message)) {
            return new ProviderError("network", message, { retryable: true, cause });
        }
        return new ProviderError("unknown", message, { cause });
    }
}

/* ------------------------- 内部工具 ------------------------- */

const ZERO_USAGE: AssistantMessage["usage"] = {
    input: 0,
    output: 0,
    cacheRead: 0,
    cacheWrite: 0,
    totalTokens: 0,
    cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 },
};

function partText(part: MessagePart): string {
    return part.type === "text" ? part.text : "";
}

function stringify(output: unknown): string {
    return typeof output === "string" ? output : JSON.stringify(output);
}

function toContentTypes(input: readonly string[]): ContentType[] {
    const types: ContentType[] = ["text"];
    if (input.includes("image")) types.push("image");
    return types;
}

function toFinishReason(reason: AssistantMessage["stopReason"]): LLMFinishReason {
    switch (reason) {
        case "length":
            return "length";
        case "toolUse":
            return "tool_calls";
        default:
            return "stop";
    }
}
