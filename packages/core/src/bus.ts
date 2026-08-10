/**
 * MessageBus：Agent 的唯一对外通信端口。
 *
 * 本地与分布式语义一致：send / subscribe 是唯一原语，
 * 分布式场景由 Transport 适配（路由 / 序列化 / 投递语义下沉到实现）。
 */

import type { AgentMessage } from "./message.ts";

/** 总线信封：消息 + 收发方。 */
export interface Envelope {
    id: string;
    /** 发送方 AgentId（缺省表示宿主 / 外部实体）。 */
    from?: string;
    /** 接收方 AgentId（缺省表示广播）。 */
    to?: string;
    message: AgentMessage;
    timestamp: number;
}

export interface MessageBus {
    /** 发送消息（异步入队；本地实现同步分发）。 */
    send(envelope: Envelope): void;
    /** 订阅到达消息；返回退订函数。 */
    subscribe(handler: (envelope: Envelope) => void): () => void;
}
