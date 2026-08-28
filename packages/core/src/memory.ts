import type { Awaitable } from "./types.ts";

export interface IMemoryChunk<T> {
    id: string;
    content: T;
    timestamp: number; // epoch ms
    keywords: string[];
    meta?: Record<string, unknown>;
}

export interface IMemoryScope {
    sessionId?: string;
    agentId?: string;
    workspace?: string;
    userspace?: string;
}

export interface IMemoryQuery {}
export interface IMemory<T = string> {
    add(chunk: IMemoryChunk<T>): Promise<void>;

    recall(): Promise<void>;

    clear(scope?: IMemoryScope): Promise<void>;
}

export type MemoryRecordType = "message" | "summary" | "fact";

export interface MemoryRecord {
    id: string;
    type: MemoryRecordType;
    /** 序列化内容（消息 JSON / 摘要文本 / 事实）。 */
    content: string;
    /** 重要性权重，供压缩与检索排序。 */
    importance?: number;
    createdAt: number;
    metadata?: Record<string, unknown>;
}

export interface MemoryQuery {
    sessionId?: string;
    keywords?: string[];
    limit?: number;
    /** 支持向量检索的实现按语义召回。 */
    vector?: string;
}

export interface IMemory {
    /** 实现标识："in-memory" | "file" | "sqlite" | "vector" ... */
    readonly kind: string;
    recall(query: MemoryQuery): Awaitable<MemoryRecord[]>;
    store(records: MemoryRecord[]): Awaitable<void>;
    forget(recordIds: string[]): Awaitable<void>;
    clear(): Awaitable<void>;
    /** 把低权重历史折叠成摘要（可选能力，供 ContextPolicy.compress 使用）。 */
    summarize?(records: MemoryRecord[]): Awaitable<MemoryRecord>;
}
