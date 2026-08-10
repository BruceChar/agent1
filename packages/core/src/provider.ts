/**
 * LLM Provider 抽象（依赖倒置）。
 *
 * 原则：框架核心只依赖本接口，不导入任何具体 SDK；厂商差异由 Adapter 收敛。
 *   - 短期：用 OpenAI SDK 封装 OpenAICompatibleProvider（DeepSeek / Kimi / 智谱…）
 *   - 长期：出现不兼容厂商时新增 Adapter，框架核心零改动
 *
 * 统一一次性补全（ask）与流式补全（askStream），预留工具调用能力。
 */

import type { ToolCall, ToolSchema } from "./tool.ts";

export type ProviderRole = "system" | "user" | "assistant" | "tool";

/** 与厂商无关的消息（OpenAI 兼容格式；Adapter 负责与厂商格式互转）。 */
export interface ProviderMessage {
    role: ProviderRole;
    content: string;
    /** assistant 请求调用工具。 */
    toolCalls?: ToolCall[];
    /** tool 角色回填时指向的调用 id。 */
    toolCallId?: string;
    /** assistant 思维链（DeepSeek v4 要求：带 tools 的轮次后续请求必须原样回传）。 */
    reasoning?: string;
    metadata?: Record<string, unknown>;
}

/** 通用请求参数；extra 容纳厂商特有参数（透传）。 */
export interface LLMRequest {
    /** 缺省使用 provider.defaultModel。 */
    model?: string;
    messages: ProviderMessage[];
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

/** 静态能力描述。 */
export interface ProviderCapabilities {
    supportsToolCalls: boolean;
    supportsStreaming: boolean;
    maxTokens?: number;
    supportedInputTypes?: string[];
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
