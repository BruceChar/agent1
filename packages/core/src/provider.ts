
import type { AgentMessage } from "./message.ts";
import type { ToolCall, ToolSchema } from "./tool.ts";

export type ContentType = "text" | "image" | "audio" | "video" | "file";

export interface LLMRequest {
    /** 缺省使用 provider.defaultModel。 */
    model?: string;
    messages: AgentMessage[];
    temperature?: number;
    tools?: ToolSchema[];
    stop?: string[];
    signal?: AbortSignal;
    extra?: Record<string, unknown>;
}

export interface LLMUsage {
    promptTokens?: number;
    completionTokens?: number;
    cacheTokens?: number;
    totalTokens?: number;
}

export type LLMFinishReason = "stop" | "tool_calls" | "length" | "content_filter" | "error";

/** 标准响应。 */
export interface LLMResponse {
    id: string;
    model: string;
    content: string | null;
    toolCalls?: ToolCall[];
    /** 思维链摘要（如 deepseek-reasoner 的 reasoning_content）。 */
    reasoning?: string;
    usage?: LLMUsage;
    finishReason: LLMFinishReason;
}

/** 流式块。 */
export interface LLMStreamChunk {
    contentDelta: string;
    /** 思维链增量（如 DeepSeek 的 reasoning_content）。 */
    reasoningDelta?: string;
    toolCallDelta?: Partial<ToolCall>;
    finishReason?: LLMFinishReason;
    usage?: LLMUsage;
}

/** 模型能力描述：输入 / 输出两面，内容类型用联合类型约束。 */
export interface ProviderCapabilities {
    supportsToolCalls: boolean;
    supportsStreaming: boolean;
    /** 上下文窗口（输入 token 上限）。 */
    maxInputTokens?: number;
    /** 单次最大输出 token。 */
    maxOutputTokens?: number;
    /** 支持的输入内容类型。 */
    inputTypes: ContentType[];
    /** 支持的输出内容类型（如图像生成模型输出 image）。 */
    outputTypes: ContentType[];
    /** 是否支持结构化输出（JSON mode / schema）。 */
    supportsStructuredOutput?: boolean;
}

export interface ProviderModel {
    id: string;
    name: string;
    capabilities: ProviderCapabilities;
}

/**
 * 统一 LLM 接入接口：框架核心只依赖它。
 * 实现：OpenAICompatibleProvider（openai SDK）或任意厂商自定义 Adapter。
 * 对外方法：ask（一次性补全）/ askStream（流式补全）。
 */
export interface LLMProvider {
    readonly id: string;
    readonly name: string;
    readonly defaultModel?: string;
    readonly models: ProviderModel[];

    ask(request: LLMRequest): Promise<LLMResponse>;

    askStream(request: LLMRequest): AsyncIterable<LLMStreamChunk>;

    listModels?(): Promise<string[]>;

    userBalance?(): Promise<{ balance: number; currency: string }>;
}
