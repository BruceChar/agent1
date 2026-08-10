/**
 * LLM Provider 抽象（依赖倒置）。
 *
 * 原则：框架核心只依赖本接口，不导入任何具体 SDK；厂商差异由 Adapter 收敛。
 *   - 短期：用 OpenAI SDK 封装 OpenAICompatibleProvider（DeepSeek / Kimi / 智谱…）
 *   - 长期：出现不兼容厂商时新增 Adapter，框架核心零改动
 *
 * 统一一次性补全（ask）与流式补全（askStream），预留工具调用能力。
 */

import type { AgentMessage } from "./message.ts";
import type { ToolCall, ToolSchema } from "./tool.ts";

/** 模型可消费 / 生产的内容类型（联合类型，不再是裸 string）。 */
export type ContentType = "text" | "image" | "audio" | "video" | "file";

/**
 * 通用请求参数；消息为全系统统一的 AgentMessage（单一货币），
 * 厂商格式转换由 Adapter 完成；extra 容纳厂商特有参数（透传）。
 */
export interface LLMRequest {
    /** 缺省使用 provider.defaultModel。 */
    model?: string;
    messages: AgentMessage[];
    temperature?: number;
    maxTokens?: number;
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
    /** 客户端绑定的默认模型；LLMRequest.model 缺省时使用。 */
    readonly defaultModel?: string;
    readonly models: ProviderModel[];
    /** 一次性补全。 */
    ask(request: LLMRequest): Promise<LLMResponse>;
    /** 流式补全，返回 AsyncIterable（Node / 浏览器均可 for await）。 */
    askStream(request: LLMRequest): AsyncIterable<LLMStreamChunk>;
    /** 动态模型列表查询（可选）。 */
    listModels?(): Promise<string[]>;
}
