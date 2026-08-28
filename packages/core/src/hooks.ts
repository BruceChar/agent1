import type { LLMRequest, LLMResponse } from "./provider.ts";
import type { CallMetadata } from "./runtime.ts";

export interface CallHook {
    onBefore?(callId: string, request: LLMRequest, attempt: number, metadata: CallMetadata): Promise<void>;
    onAfter?(callId: string, response: LLMResponse, attempt: number, latencyMs: number): Promise<void>;
    onRetry?(callId: string, attempt: number, error: Error, nextDelayMs: number): Promise<void>;
    onFail?(callId: string, error: Error, totalLatencyMs: number, totalAttempts: number): Promise<void>;
}

export interface StreamCallHook {
    onBefore?(callId: string, request: LLMRequest, metadata: CallMetadata): Promise<void>;
    onFirstToken?(callId: string, latencyMs: number): Promise<void>;
    onEnd?(callId: string, response: LLMResponse, totalLatencyMs: number): Promise<void>;
    onFail?(callId: string, error: Error, totalLatencyMs: number): Promise<void>;
}
