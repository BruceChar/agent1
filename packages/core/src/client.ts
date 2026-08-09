/**
 * LLM Client 抽象：在 LLMProvider 之上统一错误码、重试（指数退避）、日志与超时。
 */

import type { AgentLogger } from "./types.ts";
import type {
    LLMProvider,
    LLMRequest,
    LLMResponse,
    LLMStreamChunk,
    ProviderMessage,
} from "./provider.ts";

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

/** 默认映射器：透传 ProviderError；其余按消息特征启发式归类。 */
export const defaultErrorMapper: ProviderErrorMapper = {
    map(error, _request) {
        if (error instanceof ProviderError) {
            return error;
        }
        if (error instanceof Error) {
            const message = error.message;
            if (/rate.?limit|429/i.test(message)) {
                return new ProviderError("rate_limit", message, { retryable: true, cause: error });
            }
            if (/context.?length|maximum context|tokens?/i.test(message)) {
                return new ProviderError("context_length_exceeded", message, { cause: error });
            }
            if (/unauthorized|api[ _-]?key|401|403/i.test(message)) {
                return new ProviderError("auth", message, { cause: error });
            }
            if (/timeout|ETIMEDOUT|aborted/i.test(message)) {
                return new ProviderError("timeout", message, { retryable: true, cause: error });
            }
            if (/fetch failed|ECONNREFUSED|ENOTFOUND|ENETUNREACH|network/i.test(message)) {
                return new ProviderError("network", message, { retryable: true, cause: error });
            }
            return new ProviderError("unknown", message, { cause: error });
        }
        return new ProviderError("unknown", String(error), { cause: error });
    },
};

/** 引擎依赖的模型访问面：complete + completeStream（含重试 / 错误映射 / 日志）。 */
export interface LLMClient {
    readonly provider: LLMProvider;
    complete(request: LLMRequest): Promise<LLMResponse>;
    completeStream(request: LLMRequest): AsyncIterable<LLMStreamChunk>;
}

export interface LLMClientOptions {
    provider: LLMProvider;
    logger?: AgentLogger;
    errorMapper?: ProviderErrorMapper;
    /** 可重试错误的最大重试次数；默认 3。 */
    maxRetries?: number;
    /** 指数退避基数（ms）；默认 250。 */
    retryBaseDelayMs?: number;
    /** 单次请求超时（ms）；默认 60_000。 */
    timeoutMs?: number;
    onRetry?(attempt: number, error: ProviderError, delayMs: number): void;
}

const DEFAULT_MAX_RETRIES = 3;
const DEFAULT_RETRY_BASE_DELAY_MS = 250;
const DEFAULT_TIMEOUT_MS = 60_000;

function sleep(ms: number): Promise<void> {
    return new Promise((resolve) => {
        setTimeout(resolve, ms);
    });
}

function withTimeout(
    signal: AbortSignal | undefined,
    timeoutMs: number,
): { signal: AbortSignal; timedOut: boolean; cleanup: () => void } {
    const controller = new AbortController();
    let timedOut = false;
    let timer: ReturnType<typeof setTimeout> | undefined;

    const onAbort = (): void => {
        controller.abort(signal?.reason);
    };
    if (signal) {
        signal.addEventListener("abort", onAbort, { once: true });
    }
    if (timeoutMs > 0) {
        timer = setTimeout(() => {
            timedOut = true;
            controller.abort(new ProviderError("timeout", `LLM request timed out after ${timeoutMs}ms`));
        }, timeoutMs);
    }

    return {
        signal: controller.signal,
        timedOut,
        cleanup() {
            if (timer !== undefined) {
                clearTimeout(timer);
            }
            if (signal) {
                signal.removeEventListener("abort", onAbort);
            }
        },
    };
}

/** 默认 LLMClient 实现：指数退避重试 + 错误映射 + 日志 + 超时。 */
export function createLLMClient(options: LLMClientOptions): LLMClient {
    const provider = options.provider;
    const logger = options.logger;
    const mapper = options.errorMapper ?? defaultErrorMapper;
    const maxRetries = options.maxRetries ?? DEFAULT_MAX_RETRIES;
    const baseDelay = options.retryBaseDelayMs ?? DEFAULT_RETRY_BASE_DELAY_MS;
    const timeoutMs = options.timeoutMs ?? DEFAULT_TIMEOUT_MS;

    return {
        provider,

        async complete(request) {
            const timed = withTimeout(request.signal, timeoutMs);
            let attempt = 0;
            try {
                for (;;) {
                    try {
                        const response = await provider.complete({ ...request, signal: timed.signal });
                        logger?.log("debug", "llm.complete", {
                            model: request.model ?? provider.defaultModel,
                            finishReason: response.finishReason,
                        });
                        return response;
                    } catch (error) {
                        if (timed.timedOut) {
                            throw new ProviderError(
                                "timeout",
                                `LLM request timed out after ${timeoutMs}ms`,
                                { cause: error },
                            );
                        }
                        if (timed.signal.aborted) {
                            throw new ProviderError("aborted", "LLM request aborted", { cause: error });
                        }
                        const mapped = mapper.map(error, request);
                        if (!mapped.retryable || attempt >= maxRetries) {
                            throw mapped;
                        }
                        const delay = baseDelay * 2 ** attempt;
                        logger?.log("warn", "llm.complete.retry", {
                            code: mapped.code,
                            attempt,
                            delayMs: delay,
                        });
                        options.onRetry?.(attempt, mapped, delay);
                        await sleep(delay);
                        attempt += 1;
                    }
                }
            } finally {
                timed.cleanup();
            }
        },

        async *completeStream(request) {
            const timed = withTimeout(request.signal, timeoutMs);
            try {
                for await (const chunk of provider.completeStream({ ...request, signal: timed.signal })) {
                    yield chunk;
                }
            } catch (error) {
                const mapped = mapper.map(error, request);
                logger?.log("warn", "llm.stream.error", {
                    code: mapped.code,
                    message: mapped.message,
                });
                throw mapped;
            } finally {
                timed.cleanup();
            }
        },
    };
}

export interface AskSimpleOptions {
    system?: string;
    model?: string;
    temperature?: number;
    maxTokens?: number;
}

/** 便捷文本入口：纯 prompt → 文本。 */
export async function askSimple(
    client: LLMClient,
    input: string,
    options: AskSimpleOptions = {},
): Promise<string> {
    const messages: ProviderMessage[] = [];
    if (options.system) {
        messages.push({ role: "system", content: options.system });
    }
    messages.push({ role: "user", content: input });

    const request: LLMRequest = { messages };
    if (options.model !== undefined) request.model = options.model;
    if (options.temperature !== undefined) request.temperature = options.temperature;
    if (options.maxTokens !== undefined) request.maxTokens = options.maxTokens;

    const response = await client.complete(request);
    return response.content ?? "";
}
