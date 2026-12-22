/**
 * 上下文抽象：Agent 会话的工作记忆（“地址空间”）。
 *
 * 边界：只持有当前会话状态（消息 + 变量 + 快照）；
 * 窗口管理（pin / retail / compress / trim）由 ContextPolicy 提供；
 * 长期持久化由 AgentMemory 提供。三者职责分离。
 */

import type { Awaitable } from "./types.ts";
import type { AgentMessage, MessageRole } from "./message.ts";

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
 * 上下文统计：session 级“占用”画像。
 * 它是 ContextPolicy 压缩 / 合并 / 裁剪决策的依据（消息数、token 估算、窗口上限、使用率）。
 */
export interface ContextStats {
    /** 会话消息数。 */
    messageCount: number;
    /** 当前上下文 token 估算。 */
    tokenEstimate: number;
    /** 上下文窗口上限（token），缺省未配置。 */
    maxTokens?: number;
    /** 使用率（tokenEstimate / maxTokens，0-1），maxTokens 存在时才有。 */
    usageRatio?: number;
    /** 各角色消息数。 */
    byRole: Partial<Record<MessageRole, number>>;
    /** 估算方式。 */
    estimator: "heuristic" | "exact" | "unknown";
}

/**
 * 窗口策略：决定“哪些内容可见”。
 * 内部可以组合 pin（固定可靠片段）、tail（重排到窗口尾部）、
 * compress（压缩低权重历史为摘要）等策略。
 * options.stats 是运行时算好的上下文统计（消息数 / token 估算 / 使用率），
 * options.maxTokens 是窗口上限、options.compressThreshold 是预算里的压缩阈值
 * —— 策略据此决定压缩 / 合并 / 裁剪。
 */
export interface ContextPolicy {
    readonly name: string;
    buildView(
        context: AgentContext,
        options: { stats: ContextStats; maxTokens?: number; compressThreshold?: number },
    ): Awaitable<ContextView>;
}
