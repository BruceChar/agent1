/**
 * Agent 顶层定义：Agent 契约（专注本文件）。
 *
 * 边界划分：
 *   - AgentSpec      与 Provider 无关的声明式配置：
 *                    name / systemPrompt / 工具白名单 / maxSteps / 上下文选项
 *   - Provider       LLMProvider 接口：ask / askSimple / askStream；
 *                    model / maxTokens / temperature 等与模型相关的配置
 *                    跟随 Provider，不进 AgentSpec
 *   - AgentEngine    范式实现（ReAct / PreThink-Plan-Execute / 自研），可整体替换
 *   - Agent          运行时实例：创建（createAgent）→ run() 无参启动
 *
 * 关键约定：
 *   - 创建：createAgent(spec, deps, options?) 由 Agent 实现包提供
 *     （core 不定义工厂），输入在创建时注入上下文
 *   - run()：无参数入口，内部循环 engine.next() 直到 done
 *   - clone()：干净上下文 + 共享能力（provider / tools / memory）的独立实例
 *   - cloneWithContext()：复制当前上下文快照的独立实例
 *   - updateProvider()：执行中更换 LLM 客户端
 *   - updateEngine()：执行中更换范式引擎（当前 state 移交）
 *
 * 依赖方向：core 只定义抽象，不引用任何其他包；实现依赖 core。
 */

import type { AgentAttachment, AgentMessage } from "./message.ts";
import type { LLMProvider, LLMUsage } from "./provider.ts";
import type { AgentContext, ContextOptions } from "./context.ts";
import type { AgentMemory } from "./memory.ts";
import type { AgentStep, AgentStopReason } from "./state.ts";
import type { AgentEngine, AgentParadigm } from "./loop-engine.ts";

/** 单次执行预算：运行时统一执行（范式不再自行判断），超限即终止。 */
export interface AgentBudget {
    /** 最大步数。 */
    maxSteps?: number;
    /** 最大累计 token 用量。 */
    maxTokens?: number;
    /** 最大单步耗时（ms）。 */
    maxStepTimeMs?: number;
}

/** Agent 声明式定义：只含与 Provider 无关的配置。 */
export interface AgentSpec {
    /** 可选；缺省由实现生成唯一 id。 */
    id?: string;
    name: string;
    description?: string;
    systemPrompt?: string;
    /** 工具白名单；缺省 = 全部可用工具。 */
    tools?: string[];
    /** 执行预算（steps / tokens / time），由运行时统一执行。 */
    budget?: AgentBudget;
    /** 上下文窗口选项（初始消息 / 消息上限）。 */
    context?: ContextOptions;
}

/** 创建 Agent 时注入的输入（由实现包的 createAgent 消费）。 */
export interface AgentInput {
    text: string;
    sessionId?: string;
    /** 附加多模态内容（图片 / 音频 / 视频 / 文件，含结构化文件）。 */
    attachments?: AgentAttachment[];
}

/** submit() 每轮运行选项：本轮信号（不传入则沿用上一次的设置）。 */
export interface AgentRunOptions {
    signal?: AbortSignal;
}

/** run() 的执行结果：结果、轨迹、用量与终止原因。 */
export interface AgentRunResult {
    /** 最终答案；未产出（error / max_steps）时缺省。 */
    finalAnswer?: string;
    /** 执行结束后的会话消息快照。 */
    messages: AgentMessage[];
    /** 逐步执行记录（步骤事件日志）。 */
    steps: AgentStep[];
    /** 本轮累计 LLM token 用量。 */
    usage?: LLMUsage;
    stopReason: AgentStopReason;
    /** stopReason 为 "error" 时的原始错误（保留 ProviderError 等具体类型）。 */
    error?: Error;
}

/**
 * Agent 运行时实例。创建后 run() 无参数启动；
 * 克隆 / 更换 Provider / 更换引擎都在这一层控制。
 */
export interface Agent {
    readonly id: string;
    readonly spec: AgentSpec;
    /** 当前模型接入（LLMProvider；可以是裸 Provider 或装饰器，Agent 无感知）。 */
    readonly provider: LLMProvider;
    readonly context: AgentContext;
    readonly memory: AgentMemory;
    /** 当前范式引擎（updateEngine 后更新）。 */
    readonly engine: AgentEngine;

    /** 启动执行：无参数，循环 engine.next() 直到 done，返回执行结果。 */
    run(): Promise<AgentRunResult>;

    /** 提交一轮输入并执行：写入上下文 → 引擎重置到初始状态 → run()。多轮会话复用同一 Agent。 */
    submit(input: AgentInput, options?: AgentRunOptions): Promise<AgentRunResult>;

    /** 克隆：干净上下文，共享 provider / tools / memory 等能力，可独立执行。 */
    clone(): Agent;

    /** 克隆：复制当前上下文快照，可独立执行。 */
    cloneWithContext(): Agent;

    /** 执行中更换模型接入（传入组装好的 Provider / 装饰器；Agent 只认 LLMProvider 接口）。 */
    updateProvider(provider: LLMProvider): void;

    /** 执行中更换范式：新引擎从当前状态继续（不认识的阶段则重新初始化）。 */
    updateEngine(paradigm: AgentParadigm): void;

    dispose(): Promise<void>;
}
