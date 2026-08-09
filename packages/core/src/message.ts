/**
 * 消息抽象：Agent 与外界（用户、工具、模型、其他 Agent）交互的统一单元。
 *
 * 边界：只描述“一条消息长什么样”，不关心存储、传输与厂商差异；
 * 厂商消息格式的差异由 MessageCodec 收敛（上层实现）。
 */

import type { ToolCall, ToolResult } from "./tool.ts";
import type { ProviderMessage } from "./provider.ts";

export type MessageRole = "system" | "user" | "assistant" | "tool";

export interface TextPart {
    type: "text";
    text: string;
}

/** assistant 消息中声明要调用的工具。 */
export interface ToolCallPart {
    type: "tool-call";
    call: ToolCall;
}

/** tool 消息中回填的工具结果。 */
export interface ToolResultPart {
    type: "tool-result";
    result: ToolResult;
}

/** 多模态内容片段（后续可扩展 image / audio 等）。 */
export type MessagePart = TextPart | ToolCallPart | ToolResultPart;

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
 * 消息编解码器：AgentMessage ⇄ ProviderMessage。
 * 引擎只操作 AgentMessage，进出 Provider 时由此转换。
 */
export interface MessageCodec {
    toProvider(messages: AgentMessage[]): ProviderMessage[];
    fromProvider(messages: ProviderMessage[]): AgentMessage[];
}
