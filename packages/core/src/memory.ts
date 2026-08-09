/**
 * 记忆抽象：长期记忆，不在乎存储形式（内存 / 磁盘 / 数据库 / 向量库）。
 *
 * 边界：只负责“记什么、怎么查”，不参与推理；
 * 引擎在 think 前 recall，在 observe / act 后 store。
 */

import type { Awaitable } from "./types.ts";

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

export interface AgentMemory {
    /** 实现标识："in-memory" | "file" | "sqlite" | "vector" ... */
    readonly kind: string;
    recall(query: MemoryQuery): Awaitable<MemoryRecord[]>;
    store(records: MemoryRecord[]): Awaitable<void>;
    forget(recordIds: string[]): Awaitable<void>;
    clear(): Awaitable<void>;
    /** 把低权重历史折叠成摘要（可选能力，供 ContextPolicy.compress 使用）。 */
    summarize?(records: MemoryRecord[]): Awaitable<MemoryRecord>;
}
