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

import type { AgentRunResult, AgentSpec } from "./agent.ts";
import type { AgentContext, ContextPolicy } from "./context.ts";
import type { AgentMemory } from "./memory.ts";
import type { AgentMessage } from "./message.ts";
import type { LLMProvider, LLMResponse, LLMUsage } from "./provider.ts";
import type { ToolCall, ToolResult, ToolSchema } from "./tool.ts";
import type { CapabilityRegistry, Workspace } from "./capability.ts";
import type { MessageBus } from "./bus.ts";
import type { AgentLogger, Awaitable } from "./types.ts";
import type { AgentOutput, AgentState, AgentStep } from "./state.ts";

/**
 * 运行时事件流：Agent 执行过程中所有可观测事件。
 * 观察者（CLI / UI / 日志 / tracing）订阅它，替代散落的单点回调。
 */
export type AgentEvent =
    /** 模型文本增量（流式输出）。 */
    | { type: "stream"; text: string }
    /** 思维链增量。 */
    | { type: "reasoning"; text: string }
    /** 工具调用开始（含参数）。 */
    | { type: "tool-call"; call: ToolCall }
    /** 工具执行完成（含结果）。 */
    | { type: "tool-result"; result: ToolResult }
    /** 每步完成（状态流转 + 本步产物）。 */
    | { type: "step"; step: AgentStep }
    /** 累计 token 用量更新。 */
    | { type: "usage"; usage: LLMUsage }
    /** 整轮执行结束。 */
    | { type: "finished"; result: AgentRunResult }
    /** 执行出错（run 结果 error 非空时发出）。 */
    | { type: "error"; error: Error };

/** 事件观察者：订阅 AgentEvent。 */
export interface AgentObserver {
    onEvent(event: AgentEvent): void;
}

/** 引擎的依赖注入面：spec（声明式）之外的运行时组件全部在此。 */
export interface AgentDependencies {
    /**
     * 统一模型接入接口（LLMProvider）。重试 / 日志 / 错误映射 / 监测等横切关注点
     * 由 client 层（@agent-one/provider-client，同样实现 LLMProvider）完成，引擎无感知。
     */
    provider: LLMProvider;
    context: AgentContext;
    memory: AgentMemory;
    /** 能力面（Tool / MCP / HTTP / Skill 统一）。 */
    capabilities: CapabilityRegistry;
    /** Session 文件作用域：解析后注入 InvokeContext，能力不自决环境。 */
    workspace?: Workspace;
    /** Agent 的唯一对外通信端口。 */
    bus: MessageBus;
    /** 上下文窗口策略（pin / retail / compress）。 */
    policy?: ContextPolicy;
    logger?: AgentLogger;
    signal?: AbortSignal;
    /** 运行时事件观察者（流式文本 / 工具轨迹 / 步骤 / 完成）。 */
    observers?: AgentObserver[];
    /** 工具执行前的审批钩子；拒绝（false）的调用将返回 isError 结果。 */
    approveTool?: (call: ToolCall) => Awaitable<boolean>;
}

/** 引擎调用模型的请求（消息为单一货币 AgentMessage）。 */
export interface AskRequest {
    messages: AgentMessage[];
    tools?: ToolSchema[];
    model?: string;
    maxTokens?: number;
    temperature?: number;
    extra?: Record<string, unknown>;
}

/** 引擎视角的运行时快照：模型可见消息 + 白名单工具 schema。 */
export interface EngineView {
    messages: AgentMessage[];
    tools: ToolSchema[];
}

/**
 * 引擎能力句柄：范式只能通过这些端口触达运行时（最小权限 / 依赖倒置）。
 * 引擎不再接触 context / memory / tools / provider 实现：
 *   - view()：只读构建模型可见视图；
 *   - ask()：只读调用模型（错误原样抛出，由运行时统一兜底）；
 *   - execute()：执行工具调用（审批钩子在此生效）。
 * 写入（消息 / 记忆）由引擎通过 AgentOutput 声明，运行时统一提交。
 */
export interface EngineEffects {
    view(): Promise<EngineView>;
    ask(request: AskRequest): Promise<LLMResponse>;
    execute(calls: ToolCall[]): Promise<ToolResult[]>;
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
        options?: {
            initialState?: AgentState;
            /** 事件转发钩子：引擎事件经它上抛给 Agent 内核统一分发。 */
            emit?: (event: AgentEvent) => void;
        },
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
        effects: EngineEffects,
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
