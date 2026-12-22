/**
 * 上下文实现：内存版 AgentContext + 默认窗口策略。
 */

import type {
    AgentContext,
    AgentMessage,
    ContextPolicy,
    ContextSnapshot,
    ContextStats,
    ContextView,
} from "@agent-one/core";
import { randomId } from "./engines/shared.ts";

export class InMemoryContext implements AgentContext {
    readonly sessionId: string;
    private readonly store: AgentMessage[] = [];
    private readonly variables: Record<string, unknown> = {};

    constructor(sessionId: string = randomId()) {
        this.sessionId = sessionId;
    }

    get messages(): readonly AgentMessage[] {
        return this.store;
    }

    append(message: AgentMessage): void {
        this.store.push(message);
    }

    appendMany(messages: AgentMessage[]): void {
        this.store.push(...messages);
    }

    replace(messages: AgentMessage[]): void {
        this.store.splice(0, this.store.length, ...messages);
    }

    clear(): void {
        this.store.length = 0;
    }

    get<T = unknown>(key: string): T | undefined {
        return this.variables[key] as T | undefined;
    }

    set(key: string, value: unknown): void {
        this.variables[key] = value;
    }

    snapshot(): ContextSnapshot {
        return { messages: [...this.store], variables: { ...this.variables } };
    }

    restore(snapshot: ContextSnapshot): void {
        this.store.splice(0, this.store.length, ...snapshot.messages);
        for (const key of Object.keys(this.variables)) {
            delete this.variables[key];
        }
        Object.assign(this.variables, snapshot.variables);
    }
}

export function createContext(sessionId?: string): AgentContext {
    return new InMemoryContext(sessionId);
}

/** 粗估消息 token：消息开销 4 + 文本按 4 字符/token + 多模态固定值（仅供策略决策，非计费）。 */
export function estimateTokens(messages: readonly AgentMessage[]): number {
    let tokens = 0;
    for (const message of messages) {
        tokens += 4;
        for (const part of message.content) {
            switch (part.type) {
                case "text":
                    tokens += Math.ceil(part.text.length / 4);
                    break;
                case "image":
                case "audio":
                case "video":
                    tokens += 256;
                    break;
                case "file":
                    tokens += 32;
                    break;
                case "tool-call":
                case "tool-result":
                    tokens += 16;
                    break;
            }
        }
    }
    return tokens;
}

/** 计算上下文统计（实现层：估算 token 并聚合角色分布）；maxTokens 传入窗口上限时附带使用率。 */
export function computeContextStats(messages: readonly AgentMessage[], maxTokens?: number): ContextStats {
    const tokenEstimate = estimateTokens(messages);
    const byRole: ContextStats["byRole"] = {};
    for (const message of messages) {
        byRole[message.role] = (byRole[message.role] ?? 0) + 1;
    }
    const stats: ContextStats = {
        messageCount: messages.length,
        tokenEstimate,
        byRole,
        estimator: "heuristic",
    };
    if (maxTokens !== undefined) {
        stats.maxTokens = maxTokens;
        if (maxTokens > 0) {
            stats.usageRatio = tokenEstimate / maxTokens;
        }
    }
    return stats;
}

/** 默认窗口策略：原样返回全部消息（不做 pin / compress）。 */
export const identityPolicy: ContextPolicy = {
    name: "identity",
    buildView(context: AgentContext): ContextView {
        const messages = [...context.messages];
        return { messages, total: messages.length, truncated: false };
    },
};

/**
 * 基于统计的窗口策略示例：当上下文占用超过窗口上限（或压缩阈值）时，
 * 保留系统消息 + 最近消息，裁剪中间历史 —— 展示 ContextStats 如何作为压缩依据。
 */
export function tailWindowPolicy(options?: { keepMessages?: number }): ContextPolicy {
    const keep = options?.keepMessages ?? 30;
    return {
        name: "tail-window",
        buildView(context, { stats, maxTokens, compressThreshold }) {
            const messages = [...context.messages];
            const limit = maxTokens ?? stats.maxTokens;
            const overLimit = limit !== undefined && stats.tokenEstimate > limit;
            const overThreshold =
                compressThreshold !== undefined &&
                stats.usageRatio !== undefined &&
                stats.usageRatio > compressThreshold;
            const truncated = overLimit || overThreshold;
            if (!truncated || messages.length <= keep) {
                return { messages, total: messages.length, truncated: false, tokenEstimate: stats.tokenEstimate };
            }
            // 保留系统消息 + 最后 keep 条
            const head = messages.filter((m) => m.role === "system");
            const tail = messages.slice(-keep);
            const merged = [...head, ...tail.filter((m) => !head.includes(m))];
            return { messages: merged, total: merged.length, truncated: true, tokenEstimate: stats.tokenEstimate };
        },
    };
}
