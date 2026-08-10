/**
 * 消息抽象：全系统唯一的消息货币（单一货币）。
 *
 * Agent、引擎、上下文与 Provider 请求全部流通同一种 Message：
 *   - role 与内容片段（多模态 + 工具调用/结果）只在这里定义一次；
 *   - 厂商消息格式的差异由 Provider Adapter 收敛，不存在独立的 Provider 消息模型。
 */

import type { ToolCall, ToolResult } from "./tool.ts";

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

/** 文件片段（含结构化文件，如 JSON / CSV / PDF）。 */
export interface FilePart {
    type: "file";
    data: string;
    name?: string;
    mimeType?: string;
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

/** 会话消息内容片段（多模态 + 工具调用 / 结果）。 */
export type MessagePart =
    | TextPart
    | ImagePart
    | AudioPart
    | VideoPart
    | FilePart
    | ToolCallPart
    | ToolResultPart;

/** 纯内容片段（排除工具调用 / 结果）；Adapter 映射厂商格式时使用。 */
export type ContentPart = Exclude<MessagePart, ToolCallPart | ToolResultPart>;

/** 用户可附加的内容（排除工具调用 / 结果）。 */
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
