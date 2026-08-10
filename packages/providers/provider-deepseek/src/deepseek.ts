/**
 * 兼容转发：DeepSeek Provider 的实现已迁移到 @agent-one/agent
 * （packages/agent/src/providers/deepseek.ts + openai-adapter.ts）。
 * 本文件保留以便旧引用平滑过渡，后续可直接删除本包。
 */

export {
    DEEPSEEK_BASE_URL,
    DEEPSEEK_DEFAULT_MODEL,
    DEEPSEEK_MAX_OUTPUT_TOKENS,
    deepseekModels,
    deepseekOpenAIProvider,
    createDeepSeekProvider,
    createDeepSeekClient,
} from "@agent-one/agent";
