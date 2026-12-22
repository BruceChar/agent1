/// LLM Provider contract

export type ContentType = "text" | "image" | "audio" | "video" | "file";

// ---------- Tool ----------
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
    parameters?: Record<string, unknown>; // JSON Schema
}

// ---------- Message ----------
export type MessageRole = "system" | "user" | "assistant" | "tool";

export interface TextPart {
    type: "text";
    text: string;
}

export interface ImagePart {
    type: "image";
    data: string; // data URI / URL / base64
    mimeType?: string;
}

export interface AudioPart {
    type: "audio";
    data: string;
    mimeType?: string;
}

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

export interface ReasoningPart {
    type: "reasoning";
    text: string;
}

export type MessagePart =
    | TextPart
    | ImagePart
    | AudioPart
    | VideoPart
    | FilePart
    | ToolCallPart
    | ToolResultPart
    | ReasoningPart;

export type ContentPart = Exclude<MessagePart, ToolCallPart | ToolResultPart>;

interface AgentMessageBase {
    id: string;
    createdAt: number;
    metadata?: Record<string, unknown>;
}

export interface SystemMessage extends AgentMessageBase {
    role: "system";
    content: TextPart[];
}

export interface UserMessage extends AgentMessageBase {
    role: "user";
    content: ContentPart[]; // TextPart | ImagePart | ...
}

export interface AssistantMessage extends AgentMessageBase {
    role: "assistant";
    content: (TextPart | ReasoningPart | ToolCallPart)[];
    name?: string;
}

export interface ToolMessage extends AgentMessageBase {
    role: "tool";
    content: ToolResultPart[];
    name: string; // tool name
}

export type AgentMessage = SystemMessage | UserMessage | AssistantMessage | ToolMessage;

// ---------- Request ----------
export interface StructuredOutputRequest {
    type: "json_object" | "json_schema";
    schema?: Record<string, unknown>;
}

export interface LLMRequest {
    model?: string;
    messages: AgentMessage[];
    temperature?: number;
    tools?: ToolSchema[];
    stop?: string[];
    signal?: AbortSignal;
    responseFormat?: StructuredOutputRequest;
    /** 其他特定于提供商的参数。 */
    extra?: Record<string, unknown>;
}

// ---------- Response ----------
export interface LLMTokenUsage {
    // input = cachedRead + cache miss
    inputTokens?: number;
    // including reasonTokens
    outputTokens?: number;
    cachedReadTokens?: number;
    cachedWriteTokens?: number;
    reasonTokens?: number;
    // input + output
    totalTokens?: number;
}

export type LLMFinishReason = "stop" | "tool_calls" | "length" | "content_filter";

export interface LLMResponse {
    id: string;
    model: string;
    content: string | null;
    /**
     * 完整内容片段（包括推理片段）。如果不为空，则优先使用此字段。
     */
    parts?: ContentPart[];
    /**
     * 推理内容的快捷提取（对应 parts 中 type === "reasoning" 的文本）。
     */
    reasoning?: string;
    toolCalls?: ToolCall[];
    usage?: LLMTokenUsage;
    finishReason: LLMFinishReason;
}

// ---------- Streaming ----------
export interface ToolCallDelta {
    index: number;
    id?: string;
    name?: string;
    argumentsDelta?: string;
}

export interface LLMStreamChunk {
    responseId?: string;
    contentDelta?: string;
    reasoningDelta?: string;
    toolCallDelta?: ToolCallDelta;
    finishReason?: LLMFinishReason;
    usage?: LLMTokenUsage;
}

// ---------- Provider ----------
export interface ProviderCapabilities {
    supportsToolCalls: boolean;
    supportsStreaming: boolean;
    supportsStructuredOutput?: boolean;
    supportsReasoning?: boolean;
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

export interface LLMProvider {
    readonly id: string;
    readonly name: string;
    readonly defaultModel?: string;
    readonly models: ProviderModel[];
    /** 可选的错误映射器，用于将原生错误统一为 ProviderError。 */
    readonly errorMapper?: ProviderErrorMapper;

    ask(request: LLMRequest): Promise<LLMResponse>;
    askStream(request: LLMRequest): AsyncIterable<LLMStreamChunk>;

    listModels?(): Promise<string[]>;
    getBalance?(): Promise<ProviderBalance>;
}

// ---------- Error ----------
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

    constructor(code: ProviderErrorCode, message: string, options: { retryable?: boolean; cause?: unknown } = {}) {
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
