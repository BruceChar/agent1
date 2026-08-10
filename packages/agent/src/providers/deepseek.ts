/**
 * DeepSeek Provider：基于 OpenAI 兼容适配器的厂商具体化。
 *
 * 模型（DeepSeek-V4 系列，deepseek-chat / deepseek-reasoner 已于 2026-07-24 下线）：
 *   - deepseek-v4-flash：通用 / 高并发，思考模式可选（effort: low | high）
 *   - deepseek-v4-pro：  深度推理 / Agent 场景，思考模式默认开启（effort: high | max，xhigh 映射 max）
 *
 * 注意（官方文档 requirements）：
 *   - 思考模式默认开启，effort 默认 high；可用 deepseekThinking() 生成参数经 extra 透传；
 *   - 携带 tools 参数的请求，后续所有轮次必须原样回传 reasoning_content，否则返回 400；
 *   - v4 拒绝 tool_choice="required"，引擎不会设置该参数。
 */

import type { AgentLogger, LLMProvider, ProviderModel } from "@agent-one/core";
import { createProviderProxy } from "../provider-proxy.ts";
import { createOpenAICompatibleProvider } from "./openai-adapter.ts";

export const DEEPSEEK_BASE_URL = "https://api.deepseek.com/v1";

/** 现役模型（DeepSeek-V4 系列）。 */
export const DEEPSEEK_V4_FLASH = "deepseek-v4-flash";
export const DEEPSEEK_V4_PRO = "deepseek-v4-pro";

export const DEEPSEEK_DEFAULT_MODEL = DEEPSEEK_V4_FLASH;

/** 最大输出 token（官方：1M 上下文，Flash 384K / Pro 393K）。 */
export const DEEPSEEK_V4_FLASH_MAX_OUTPUT_TOKENS = 384_000;
export const DEEPSEEK_V4_PRO_MAX_OUTPUT_TOKENS = 393_000;

/** @deprecated v4 起按模型区分，请改用 DEEPSEEK_V4_FLASH_MAX_OUTPUT_TOKENS / DEEPSEEK_V4_PRO_MAX_OUTPUT_TOKENS。 */
export const DEEPSEEK_MAX_OUTPUT_TOKENS = DEEPSEEK_V4_FLASH_MAX_OUTPUT_TOKENS;

export const deepseekModels: ProviderModel[] = [
    {
        id: DEEPSEEK_V4_FLASH,
        name: "DeepSeek V4 Flash",
        capabilities: {
            supportsToolCalls: true,
            supportsStreaming: true,
            maxInputTokens: 1_000_000,
            maxOutputTokens: DEEPSEEK_V4_FLASH_MAX_OUTPUT_TOKENS,
            inputTypes: ["text"],
            outputTypes: ["text"],
            supportsStructuredOutput: true,
        },
    },
    {
        id: DEEPSEEK_V4_PRO,
        name: "DeepSeek V4 Pro",
        capabilities: {
            supportsToolCalls: true,
            supportsStreaming: true,
            maxInputTokens: 1_000_000,
            maxOutputTokens: DEEPSEEK_V4_PRO_MAX_OUTPUT_TOKENS,
            inputTypes: ["text"],
            outputTypes: ["text"],
            supportsStructuredOutput: true,
        },
    },
];

/** 思考强度：flash 接受 low/high（xhigh 映射 high）；pro 接受 high/max（xhigh 映射 max，low 映射 high）。 */
export type DeepSeekReasoningEffort = "low" | "high" | "xhigh" | "max";

export interface DeepSeekThinkingOptions {
    /** 思考模式开关；缺省 true（官方默认开启）。 */
    enabled?: boolean;
    /** 思考强度；缺省 high（官方默认）。 */
    effort?: DeepSeekReasoningEffort;
}

/**
 * 生成 DeepSeek v4 思考模式参数（OpenAI SDK 经 extra_body 透传）。
 *
 * 用法：
 *   client.ask({ messages, extra: deepseekThinking({ enabled: true, effort: "high" }) })
 */
export function deepseekThinking(options: DeepSeekThinkingOptions = {}): Record<string, unknown> {
    const extraBody: Record<string, unknown> = {
        thinking: { type: options.enabled === false ? "disabled" : "enabled" },
    };
    if (options.effort !== undefined) {
        extraBody.reasoning_effort = options.effort;
    }
    return { extra_body: extraBody };
}

export interface DeepSeekProviderOptions {
    apiKey?: string;
    /** 显示名（默认 "DeepSeek"）。 */
    name?: string;
    /** 默认模型（默认 deepseek-v4-flash）。 */
    defaultModel?: string;
    models?: ProviderModel[];
    timeoutMs?: number;
}

export function createDeepSeekProvider(options: DeepSeekProviderOptions = {}): LLMProvider {
    const apiKey = options.apiKey ?? process.env.DEEPSEEK_API_KEY;
    return createOpenAICompatibleProvider({
        id: "deepseek",
        name: options.name ?? "DeepSeek",
        apiKeyEnv: "DEEPSEEK_API_KEY",
        baseURL: DEEPSEEK_BASE_URL,
        defaultModel: options.defaultModel ?? DEEPSEEK_DEFAULT_MODEL,
        models: options.models ?? deepseekModels,
        ...(apiKey ? { apiKey } : {}),
        ...(options.timeoutMs !== undefined ? { timeoutMs: options.timeoutMs } : {}),
    });
}

/**
 * 实际的 DeepSeek Provider 实例。
 * apiKey 在模块加载时从 DEEPSEEK_API_KEY 读取；未设置时调用才抛 auth 错误。
 */
export const deepseekOpenAIProvider: LLMProvider = createDeepSeekProvider();

/**
 * @deprecated 返回类型已是 LLMProvider（装饰器）。请用显式组装代替：
 *   createProviderProxy({ provider: createDeepSeekProvider(options), maxRetries: 2 })
 */
export function createDeepSeekClient(
    options: DeepSeekProviderOptions & { logger?: AgentLogger; maxRetries?: number } = {},
): LLMProvider {
    return createProviderProxy({
        provider: createDeepSeekProvider(options),
        ...(options.logger ? { logger: options.logger } : {}),
        ...(options.maxRetries !== undefined ? { maxRetries: options.maxRetries } : {}),
    });
}
