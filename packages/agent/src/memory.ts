/**
 * 记忆实现：内存版 AgentMemory（单进程 / 演示用途）。
 */

import type { AgentMemory, MemoryQuery, MemoryRecord } from "@agent-one/core";

export function createMemory(): AgentMemory {
    const records = new Map<string, MemoryRecord>();
    return {
        kind: "in-memory",
        async recall(query: MemoryQuery): Promise<MemoryRecord[]> {
            let list = [...records.values()];
            if (query.keywords?.length) {
                const keywords = query.keywords;
                list = list.filter((record) => keywords.some((keyword) => record.content.includes(keyword)));
            }
            list.sort((a, b) => (b.importance ?? 0) - (a.importance ?? 0));
            if (query.limit !== undefined) {
                list = list.slice(0, query.limit);
            }
            return list;
        },
        async store(items: MemoryRecord[]): Promise<void> {
            for (const record of items) {
                records.set(record.id, record);
            }
        },
        async forget(recordIds: string[]): Promise<void> {
            for (const id of recordIds) {
                records.delete(id);
            }
        },
        async clear(): Promise<void> {
            records.clear();
        },
    };
}
