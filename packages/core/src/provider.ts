/// LLM Provider contract
 
export type ContentType = "text" | "image" | "audio" | "video" | "file";

//! Tool
export interface ToolCall {
    id: string;
    name: string;
    arguments: Record<string, unknown>;
}

export interface ToolResult {
    callId: string;
    output: unknown;
    isError?: boolean;
    durationMs?: number;
}

export interface ToolSchema {
    name: string;
    description: string;
    parameters?: Record<string, unknown>;
}

//! Message
export type MessageRole = "system" | "user" | "assistant" | "tool";

export interface TextPart {
    type: "text";
    text: string;
}

/** 图片片段：data 为 data URI / URL / base64。 */
export interface ImagePart {
    type: "image";
    data: string;
    mimeType?: string;
}

/** 音频片段：data 为 data URI / URL / base64。 */
export interface AudioPart {
    type: "audio";
    data: string;
    mimeType?: string;
}

/** 视频片段：data 为 data URI / URL / base64。 */
export interface VideoPart {
    type: "video";
    data: string;
    mimeType?: string;
}

export interface FilePart {
    type: "file";
    data: string;
    name?: string;
    mimeType?: string;
}

export interface ToolCallPart {
    type: "tool-call";
    call: ToolCall;
}

export interface ToolResultPart {
    type: "tool-result";
    result: ToolResult;
}

export type MessagePart =
    | TextPart
    | ImagePart
    | AudioPart
    | VideoPart
    | FilePart
    | ToolCallPart
    | ToolResultPart;

export type ContentPart = Exclude<MessagePart, ToolCallPart | ToolResultPart>;

export type AgentAttachment = ContentPart;

export interface AgentMessage {
    id: string;
    role: MessageRole;
    content: MessagePart[];
    /** 工具消息对应的工具名等显示信息。 */
    name?: string;
    createdAt: number;
    metadata?: Record<string, unknown>;
}

/**
 * Request
 */
export interface LLMRequest {
    model?: string;
    messages: AgentMessage[];
    temperature?: number;
    tools?: ToolSchema[];
    stop?: string[];
    signal?: AbortSignal;
    /**（thinking / response_format / tool_choice / maxTokens …）。 */
    extra?: Record<string, unknown>;
}

export interface LLMTokenUsage {
    promptTokens?: number;
    completionTokens?: number;
    cacheTokens?: number;
    totalTokens?: number;
}

export type LLMFinishReason = "stop" | "tool_calls" | "length" | "content_filter" | "error";

export interface LLMResponse {
    id: string;
    model: string;
    content: string | null;
    reasoning?: string;
    toolCalls?: ToolCall[];
    usage?: LLMTokenUsage;
    finishReason: LLMFinishReason;
}

export interface LLMStreamChunk {
    contentDelta?: string;
    reasoningDelta?: string;
    toolCallDelta?: Partial<ToolCall>;
    finishReason?: LLMFinishReason;
    usage?: LLMTokenUsage;
}

export interface ProviderCapabilities {
    supportsToolCalls: boolean;
    supportsStreaming: boolean;
    supportsStructuredOutput?: boolean;
    maxInputTokens?: number;
    maxOutputTokens?: number;
    inputTypes: ContentType[];
    outputTypes: ContentType[];
}

export interface ProviderModel {
    id: string;
    name: string;
    capabilities: ProviderCapabilities;
}

export interface ProviderBalance {
    balance: number;
    currency: string;
}

/**
 * 
 */
export interface LLMProvider {
    readonly id: string;
    readonly name: string;
    readonly defaultModel?: string;
    readonly models: ProviderModel[];

    ask(request: LLMRequest): Promise<LLMResponse>;

    askStream(request: LLMRequest): AsyncIterable<LLMStreamChunk>;

    listModels?(): Promise<string[]>;

    getBalance?(): Promise<ProviderBalance>;
}

export type ProviderErrorCode =
    | "rate_limit"
    | "context_length_exceeded"
    | "auth"
    | "timeout"
    | "network"
    | "invalid_request"
    | "provider_unavailable"
    | "aborted"
    | "unknown";


const RETRYABLE_CODES: ReadonlySet<ProviderErrorCode> = new Set([
    "rate_limit",
    "timeout",
    "network",
    "provider_unavailable",
]);

export class ProviderError extends Error {
    readonly code: ProviderErrorCode;
    readonly retryable: boolean;
    readonly cause?: unknown;

    constructor(
        code: ProviderErrorCode,
        message: string,
        options: { retryable?: boolean; cause?: unknown } = {},
    ) {
        super(message);
        this.name = "ProviderError";
        this.code = code;
        this.retryable = options.retryable ?? RETRYABLE_CODES.has(code);
        if (options.cause !== undefined) {
            this.cause = options.cause;
        }
    }
}

export interface ProviderErrorMapper {
    map(error: unknown, request: LLMRequest): ProviderError;
}

