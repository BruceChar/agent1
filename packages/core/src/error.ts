/**
 * 统一错误契约（core 只定义契约，不含实现逻辑）：
 *   - ProviderErrorCode：跨层统一的错误码；
 *   - ProviderError：携带错误码 / 可重试语义的错误载体（各层抛与捕获都用它）；
 *   - ProviderErrorMapper：厂商错误 → ProviderError 的映射器接口。
 *
 * 默认映射器（defaultErrorMapper）是启发式实现，位于实现层（agent 包）。
 */

import type { LLMRequest } from "./provider.ts";

export type ProviderErrorCode =
    | "rate_limit"
    | "context_length_exceeded"
    | "auth"
    | "timeout"
    | "network"
    | "invalid_request"
    | "provider_unavailable"
    | "aborted"
    | "unknown";

/** 默认按错误码判定是否可重试（错误码体系的语义，属于契约）。 */
const RETRYABLE_CODES: ReadonlySet<ProviderErrorCode> = new Set([
    "rate_limit",
    "timeout",
    "network",
    "provider_unavailable",
]);

export class ProviderError extends Error {
    readonly code: ProviderErrorCode;
    readonly retryable: boolean;
    readonly cause?: unknown;

    constructor(
        code: ProviderErrorCode,
        message: string,
        options: { retryable?: boolean; cause?: unknown } = {},
    ) {
        super(message);
        this.name = "ProviderError";
        this.code = code;
        this.retryable = options.retryable ?? RETRYABLE_CODES.has(code);
        if (options.cause !== undefined) {
            this.cause = options.cause;
        }
    }
}

/** 厂商错误 → ProviderError 的映射器（Adapter 可提供专属实现）。 */
export interface ProviderErrorMapper {
    map(error: unknown, request: LLMRequest): ProviderError;
}
