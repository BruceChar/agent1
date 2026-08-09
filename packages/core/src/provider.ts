/**
 * Provider 抽象：实际的 LLMClient 实例（DeepSeek / OpenAI / 本地 LLM 等）。
 *
 * 边界：只负责“消息进、消息出”，不含任何 Agent 逻辑；
 * 工具 schema 由上层从 ToolRegistry 生成后放入 ProviderRequest。
 * model / maxTokens / temperature 等与模型相关的配置跟随 Provider
 * （客户端绑定默认模型），AgentSpec 不持有它们。
 */

import type { ToolCall, ToolResult, ToolSchema } from "./tool.ts";

export type ProviderRole = "system" | "user" | "assistant" | "tool";

export interface ProviderMessage {
    role: ProviderRole;
    content: string;
    /** assistant 请求调用工具。 */
    toolCalls?: ToolCall[];
    /** tool 角色回填时指向的调用 id。 */
    toolCallId?: string;
    metadata?: Record<string, unknown>;
}

export interface ProviderRequest {
    /** 可选；缺省使用 Provider 绑定的默认模型（defaultModel）。 */
    model?: string;
    messages: ProviderMessage[];
    /** 本次可用的工具（引擎根据 Agent 白名单从 ToolRegistry 生成）。 */
    tools?: ToolSchema[];
    temperature?: number;
    maxTokens?: number;
}

export interface ProviderUsage {
    promptTokens?: number;
    completionTokens?: number;
    totalTokens?: number;
}

/** askSimple 的选项。 */
export interface ProviderSimpleOptions {
    system?: string;
    temperature?: number;
    maxTokens?: number;
}

export type ProviderFinishReason =
    | "stop"
    | "tool_calls"
    | "length"
    | "content_filter"
    | "error";

export interface ProviderResponse {
    content: string;
    toolCalls?: ToolCall[];
    /** 思维链摘要（如 deepseek-reasoner 的 reasoning_content）。 */
    reasoning?: string;
    usage?: ProviderUsage;
    finishReason: ProviderFinishReason;
    error?: {
        code: string;
        message: string;
        details?: unknown;
    };
}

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

export interface Provider {
    readonly id: string;
    readonly name: string;
    /** 客户端绑定的默认模型；request.model 缺省时使用。 */
    readonly defaultModel?: string;
    readonly models: ProviderModel[];
    /** 统一对话入口（完整请求）。 */
    ask(request: ProviderRequest): Promise<ProviderResponse>;
    /** 简单文本入口：纯 prompt → 文本。 */
    askSimple(input: string, options?: ProviderSimpleOptions): Promise<string>;
    /** 流式入口：逐片产出响应（不支持流式的实现可 yield 单片）。 */
    askStream(request: ProviderRequest): AsyncIterable<ProviderResponse>;
}
