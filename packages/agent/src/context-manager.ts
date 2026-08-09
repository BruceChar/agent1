/**
 * 上下文实现：内存版 AgentContext + 默认窗口策略。
 */

import type {
    AgentContext,
    AgentMessage,
    ContextPolicy,
    ContextSnapshot,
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

/** 默认窗口策略：原样返回全部消息（不做 pin / compress）。 */
export const identityPolicy: ContextPolicy = {
    name: "identity",
    buildView(context: AgentContext): ContextView {
        const messages = [...context.messages];
        return { messages, total: messages.length, truncated: false };
    },
};
