/// Agent runtime contract

import type { LLMProvider, LLMRequest, LLMResponse, LLMStreamChunk } from "./provider.ts";
import type { CallHook, StreamCallHook } from "./hooks.ts";
import { ConversationContext } from "./context";
import { Memory } from "./memory";
import { v4 as uuidv4 } from "uuid";

export interface CallMetadata {
    messageSources?: Array<"system" | "history" | "user" | "tool">;
    sessionId?: string;
    traceId?: string;
    tags?: Record<string, unknown>;
    memoryUsed?: boolean;
    memoryCount?: number;
}

export interface RuntimeOptions {
    callHooks?: CallHook[];
    streamHooks?: StreamCallHook[];
    maxRetries?: number;
    timeoutMs?: number;
}

export interface Runtime extends Context, Memory, Hook{
    protected readonly provider: LLMProvider;
    protected readonly callHooks: CallHook[];
    protected readonly streamHooks: StreamCallHook[];
    protected readonly maxRetries: number;
    protected readonly timeoutMs: number;

    // 子类需要提供 Context 和 Memory 的实例
    protected abstract context: ConversationContext;
    protected abstract memory?: Memory; // 可选

    constructor(provider: LLMProvider, options: RuntimeOptions = {}) {
        this.provider = provider;
        this.callHooks = options.callHooks ?? [];
        this.streamHooks = options.streamHooks ?? [];
        this.maxRetries = options.maxRetries ?? 0;
        this.timeoutMs = options.timeoutMs ?? 30000;
    }

    /**
     * 核心调用方法：构造请求、执行 Provider 调用（带 Hook）、处理响应
     * 子类调用此方法以复用横切关注点
     */
    protected async invokeProvider(
        request: LLMRequest,
        metadata: CallMetadata,
        options?: { maxRetries?: number; timeoutMs?: number },
    ): Promise<LLMResponse> {
        const callId = uuidv4();
        const maxRetries = options?.maxRetries ?? this.maxRetries;
        const timeoutMs = options?.timeoutMs ?? this.timeoutMs;
    
    }

    protected async *invokeProviderStream(
        request: LLMRequest,
        metadata: CallMetadata,
        options?: { timeoutMs?: number },
    ): AsyncIterable<LLMStreamChunk> {
        // ... 流式调用管道
    }

    /**
     * 子类必须实现：根据当前 Context 和 Memory 构建 LLMRequest
     * 返回请求和元数据
     */
    protected abstract buildRequest(): { request: LLMRequest; metadata: CallMetadata };

    /**
     * 子类必须实现：处理 Provider 响应，更新 Context 和 Memory
     */
    protected abstract handleResponse(response: LLMResponse): Promise<void> | void;

    // 通用辅助方法...
}
