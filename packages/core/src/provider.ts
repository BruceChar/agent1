/**
 * LLM Provider 契约（第一性原理重设计）。
 *
 * 最小内核：引擎循环唯一需要的东西
 *   - ask / askStream —— 两个执行动词（一次性 / 流式），对流式错误用抛出语义；
 *   - models / defaultModel —— 会话创建期绑定校验与上下文窗口解析；
 *   - LLMRequest / LLMResponse / LLMStreamChunk —— 数据契约；
 *   - ProviderError（error.ts）—— 统一错误码 + retryable 语义。
 *
 * 扩展性（可选成员，装饰器必须透传——client 层因此保持透明）：
 *   - listModels?() —— 动态模型目录查询；
 *   - getBalance?() —— 账户余额查询（仅支持的厂商实现）；
 *   - request.extra —— 契约不建模的厂商差异（thinking / response_format / tool_choice …
 *     一律透传，由 adapter / bridge 收敛，核心不逐项建模）。
 *
 * 明确不承载（第一性边界）：
 *   - 治理（成本 / 限流 / 监测 / 预算）→ client 层（@agent-one/provider-client），不进契约；
 *   - 图像生成 → 独立的生成接口，不进 chat 契约（chat 输出恒为 text，故无 outputTypes）；
 *   - 能力声明（ProviderCapabilities）只用于创建期绑定校验，运行期不再协商；
 *   - 厂商特有的采样参数（maxTokens 等）→ request.extra，核心不建模。
 */

import type { AgentMessage } from "./message.ts";
import type { ToolCall, ToolSchema } from "./tool.ts";

/** 模型可消费的输入内容类型（多模态绑定校验用）。 */
export type ContentType = "text" | "image" | "audio" | "video" | "file";

/** 请求：单一消息货币 + 通用采样旋钮 + 厂商透传。 */
export interface LLMRequest {
    /** 缺省使用 provider.defaultModel。 */
    model?: string;
    /** 全系统统一的 AgentMessage（单一货币），厂商格式由 adapter 收敛。 */
    messages: AgentMessage[];
    temperature?: number;
    /** 工具声明（白名单过滤后的视图）。 */
    tools?: ToolSchema[];
    stop?: string[];
    signal?: AbortSignal;
    /** 厂商特有参数透传（thinking / response_format / tool_choice / maxTokens …）。 */
    extra?: Record<string, unknown>;
}

/** 用量。 */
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
    /** 思维链（如 DeepSeek reasoning_content）。 */
    reasoning?: string;
    toolCalls?: ToolCall[];
    usage?: LLMUsage;
    finishReason: LLMFinishReason;
}

/**
 * 流式块：所有字段可选——一次流可能只有文本、只有思维链、只有工具调用增量、
 * 或只有结束标记（finishReason / usage）。consumers 必须按字段存在性消费，
 * 不得假设必有 contentDelta。
 */
export interface LLMStreamChunk {
    contentDelta?: string;
    /** 思维链增量（如 DeepSeek reasoning_content）。 */
    reasoningDelta?: string;
    toolCallDelta?: Partial<ToolCall>;
    finishReason?: LLMFinishReason;
    usage?: LLMUsage;
}

/** 模型能力声明：只用于创建期绑定校验（会话创建时校验一次，运行期不再协商）。 */
export interface ProviderCapabilities {
    /** 是否支持工具调用。 */
    supportsToolCalls: boolean;
    /** 是否支持流式输出（不支持时引擎退化为一次性 ask）。 */
    supportsStreaming: boolean;
    /** 是否支持结构化输出（JSON mode / schema）；请求经 request.extra 透传。 */
    supportsStructuredOutput?: boolean;
    /** 上下文窗口（输入 token 上限）：正确性硬约束，运行时据此解析 contextLimit。 */
    maxInputTokens?: number;
    /** 单次最大输出 token。 */
    maxOutputTokens?: number;
    /** 支持的输入内容类型（多模态绑定校验用）。 */
    inputTypes: ContentType[];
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
