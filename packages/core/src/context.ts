/**
 * 上下文抽象：Agent 会话的工作记忆（“地址空间”）。
 *
 * 边界：只持有当前会话状态（消息 + 变量 + 快照）；
 * 窗口管理（pin / retail / compress / trim）由 ContextPolicy 提供；
 * 长期持久化由 AgentMemory 提供。三者职责分离。
 */

import type { Awaitable } from "./types.ts";
import type { AgentMessage } from "./message.ts";

export interface ContextOptions {
    maxMessages?: number;
    initialMessages?: AgentMessage[];
}

export interface ContextSnapshot {
    messages: AgentMessage[];
    variables: Record<string, unknown>;
}

export interface AgentContext {
    readonly sessionId: string;
    readonly messages: readonly AgentMessage[];

    append(message: AgentMessage): void;
    appendMany(messages: AgentMessage[]): void;
    replace(messages: AgentMessage[]): void;
    clear(): void;

    get<T = unknown>(key: string): T | undefined;
    set(key: string, value: unknown): void;

    snapshot(): ContextSnapshot;
    restore(snapshot: ContextSnapshot): void;
}

/** 交给模型的可见窗口。 */
export interface ContextView {
    messages: AgentMessage[];
    tokenEstimate?: number;
    total: number;
    truncated: boolean;
}

/**
 * 窗口策略：决定“哪些内容可见”。
 * 内部可以组合 pin（固定可靠片段）、tail（重排到窗口尾部）、
 * compress（压缩低权重历史为摘要）等策略。
 */
export interface ContextPolicy {
    readonly name: string;
    buildView(context: AgentContext, options?: { maxTokens?: number }): Awaitable<ContextView>;
}
