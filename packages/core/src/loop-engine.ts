/**
 * 引擎协议：范式 = AgentEngine 实现。
 *
 * 范式（ReAct / PreThink-Plan-Execute / 自研…）就是满足 AgentEngine 接口
 * 的一个实现：next() 怎么执行、每个 state 怎么流转由实现自行决定。
 *
 * 状态切换采用 type-state 风格（见 AgentPhaseHandlers / AgentStateTransition）：
 *   - 状态本身就是类型：红灯（phase: "red"）与绿灯是不同的状态类型，
 *     每个状态只暴露该状态允许的操作 —— 类似数据库只有 connected 状态才能 read；
 *   - next() 从当前状态自动流转到范式定义的下一个状态，
 *     如 红灯 → 绿灯 → 黄灯 → 红灯。
 *
 * 分层：
 *   - Agent.run（最外层入口）：控制范式替换（setParadigm）与模型切换（setModel）
 *   - AgentEngine（内层 loop）：只有 state / done / next / reset，不关心模型
 */

import type { AgentSpec } from "./agent.ts";
import type { AgentContext, ContextPolicy } from "./context.ts";
import type { AgentMemory } from "./memory.ts";
import type { MessageCodec } from "./message.ts";
import type { LLMClient } from "./client.ts";
import type { ToolRegistry } from "./tool.ts";
import type { AgentLogger } from "./types.ts";
import type { AgentOutput, AgentState, AgentStep } from "./state.ts";

/** 引擎的依赖注入面：spec（声明式）之外的运行时组件全部在此。 */
export interface AgentDependencies {
    /** LLMClient：含重试 / 错误映射 / 日志的模型访问面（底层 LLMProvider 由 client 持有）。 */
    provider: LLMClient;
    context: AgentContext;
    memory: AgentMemory;
    tools: ToolRegistry;
    /** 厂商消息编解码（AgentMessage ⇄ ProviderMessage）。 */
    codec?: MessageCodec;
    /** 上下文窗口策略（pin / retail / compress）。 */
    policy?: ContextPolicy;
    logger?: AgentLogger;
    signal?: AbortSignal;
    /** 推理文本增量回调：流式输出观察者（CLI / UI 可逐字渲染）。 */
    onDelta?: (text: string) => void;
    /** 每步执行完成后的回调（步骤事件：状态流转 + 本步产物）。 */
    onStep?: (step: AgentStep) => void;
}

/**
 * 引擎协议：所有范式（ReAct / PreThink-Plan-Execute / …）都必须实现它。
 * 实现自由决定 next() 内部执行什么操作、如何流转状态；
 * S 是范式定义的状态类型集合（type-state）。
 */
export interface AgentEngine<S extends AgentState = AgentState> {
    /** 当前状态：next() 每推进一次都会更新。 */
    readonly state: S;

    /** 终止标志：state.phase 为 "done" / "error"，或 stopReason 已设置。 */
    readonly done: boolean;

    /** 从当前状态流转到下一个状态并执行该步。调用方循环执行直到 done。 */
    next(): Promise<AgentStep<S>>;

    /** 回到初始状态（新会话 / 重置）。 */
    reset(): Promise<void>;

    /**
     * 注意：没有 setModel —— 模型切换由最外层 Agent 控制（Agent.updateProvider），
     * 引擎只管状态 loop。
     */
}

/** 范式：一个可创建引擎的工厂。注册 / 选择范式即选择一种执行策略。 */
export interface AgentParadigm {
    readonly name: string;
    /**
     * 创建范式引擎。
     * options.initialState：中途切换范式时传入当前 state，
     * 新引擎从该状态继续执行（data 原样移交，由新范式自行解释）。
     */
    create(
        spec: AgentSpec,
        deps: AgentDependencies,
        options?: { initialState?: AgentState },
    ): AgentEngine;
}

/**
 * type-state 风格的状态处理器表（可选实现辅助，协议只要求 AgentEngine）。
 *
 * 状态即权限：
 *   - key 只能是该范式真实存在的 phase（S["phase"]）；
 *   - 每个 handler 只能收到自己状态的 state（Extract 精确到 phase）；
 *   - 不存在的状态没有 handler，编译期就无法“在错误状态下执行操作”。
 * 终止状态（done / error）由引擎内部处理，不需要 handler。
 */
export type AgentPhaseHandlers<S extends AgentState> = {
    [P in S["phase"]]: (
        state: Extract<S, { phase: P }>,
        deps: AgentDependencies,
    ) => Promise<AgentOutput>;
};

/**
 * type-state 风格的状态流转表（可选实现辅助，协议只要求 AgentEngine）。
 *
 * 每个状态定义 next() 流转到哪个状态：红灯 → 绿灯、绿灯 → 黄灯…
 * 返回值为下一个状态（S 中的某个具体状态）；终止判断由引擎内部处理。
 */
export type AgentStateTransition<S extends AgentState, R extends AgentState = S> = {
    [P in S["phase"]]: (
        current: Extract<S, { phase: P }>,
        output: AgentOutput,
    ) => R;
};
