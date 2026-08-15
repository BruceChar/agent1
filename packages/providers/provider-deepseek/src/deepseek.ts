/**
 * DeepSeek Provider：厂商具体化 + 组装层（单入口）。
 *
 * 分层（自下而上）：
 *   pi-ai（@earendil-works/pi-ai）—— 协议实现 + 厂商目录（DeepSeek 模型表 / thinking 参数 /
 *     reasoning_content 回放要求等厂商知识全部内置，本包不再维护第二份）
 *   ↑ bridge（@agent-one/adapter-pi-ai）—— pi-ai ↔ LLMProvider 契约的唯一转换点
 *   ↑ client（@agent-one/provider-client）—— 日志 / 事件 / 监测 + 重试 / 超时 / 错误映射
 *   ↑ provider（本文件）—— 只做"厂商具体化 + 组装"：选 pi-ai 的 DeepSeek provider、
 *     绑定默认模型、附上默认值与事件钩子，产出开箱即用的 client。
 *
 * 设计决策：对外只有 createDeepSeekClient() 一个入口。
 *   不再暴露裸 provider 函数（createDeepSeekProvider）——那会给出第二条绕过
 *   观测/治理的调用路径，与能力层"单入口"原则一致；需要裸 provider 的高级用法
 *   直接用 @agent-one/adapter-pi-ai 组装。
 */

import { createModels } from "@earendil-works/pi-ai";
import { deepseekProvider } from "@earendil-works/pi-ai/providers/deepseek";
import { createProviderClient } from "@agent-one/provider-client";
import type { ProviderClient, ProviderClientEvent } from "@agent-one/provider-client";
import { createPiAiBridge } from "@agent-one/adapter-pi-ai";
import type { AgentLogger } from "@agent-one/core";

/** DeepSeek API base URL（pi-ai 目录内置，此处仅作常量导出供参考 / 展示）。 */
export const DEEPSEEK_BASE_URL = "https://api.deepseek.com";

/** 现役模型（DeepSeek-V4 系列，模型元数据以 pi-ai 目录为准）。 */
export const DEEPSEEK_V4_FLASH = "deepseek-v4-flash";
export const DEEPSEEK_V4_PRO = "deepseek-v4-pro";

export const DEEPSEEK_DEFAULT_MODEL = DEEPSEEK_V4_FLASH;

export interface DeepSeekClientOptions {
    /** 显式 apiKey（缺省由 pi-ai 从 DEEPSEEK_API_KEY 环境变量解析）。 */
    apiKey?: string;
    /** 显示名（默认 "DeepSeek"）。 */
    name?: string;
    /** 默认模型（默认 deepseek-v4-flash）。 */
    defaultModel?: string;
    logger?: AgentLogger;
    /** 可重试错误的最大重试次数；默认 3。 */
    maxRetries?: number;
    /** 指数退避基数（ms）；默认 250。 */
    retryBaseDelayMs?: number;
    /** 单次请求超时（ms）；默认 60_000。 */
    timeoutMs?: number;
    /** 事件观察者（日志 / 监测 / tracing）：request / stream-delta / response / retry / error。 */
    onEvent?: (event: ProviderClientEvent) => void;
}

/**
 * 开箱即用的 DeepSeek Client（唯一公开入口）：
 *   client → bridge → pi-ai(deepseek)
 * 日志 / 事件 / 监测 / 重试 / 超时全部就位；可直接注入 AgentDependencies.provider。
 */
export function createDeepSeekClient(options: DeepSeekClientOptions = {}): ProviderClient {
    // 组装（wiring）：注册 DeepSeek provider 到 Models 集合
    const models = createModels();
    models.setProvider(deepseekProvider());

    const bridge = createPiAiBridge({
        models,
        providerId: "deepseek",
        defaultModel: options.defaultModel ?? DEEPSEEK_DEFAULT_MODEL,
        ...(options.apiKey ? { apiKey: options.apiKey } : {}),
    });

    return createProviderClient({
        provider: bridge,
        ...(options.logger ? { logger: options.logger } : {}),
        ...(options.maxRetries !== undefined ? { maxRetries: options.maxRetries } : {}),
        ...(options.retryBaseDelayMs !== undefined ? { retryBaseDelayMs: options.retryBaseDelayMs } : {}),
        ...(options.timeoutMs !== undefined ? { timeoutMs: options.timeoutMs } : {}),
        ...(options.onEvent ? { onEvent: options.onEvent } : {}),
    });
}
