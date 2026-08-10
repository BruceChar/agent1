/**
 * 状态抽象：Agent 推理过程中引擎对外暴露的“可观测状态”。
 *
 * 协议边界：范式是任意的（ReAct / PreThink-Plan-Execute / 自研…），
 * core 不规定状态机 —— next() 怎么执行、每个 state 怎么流转，
 * 完全由 AgentEngine 实现决定。core 只规定状态“长什么样”：
 *   - phase 是开放字符串，范式可自定义（常见值见 AgentPhase）
 *   - data 是范式私有数据区；中途切换范式时原样移交，由新范式自行解释
 *   - AgentState 按 phase 泛型化，范式可以把每个状态定义成独立类型
 *     （type-state 风格：红灯 / 绿灯 / 黄灯是不同的状态类型）
 */

import type { AgentMessage } from "./message.ts";
import type { MemoryRecord } from "./memory.ts";
import type { LLMUsage } from "./provider.ts";
import type { ToolCall, ToolResult } from "./tool.ts";

/**
 * 阶段名。常见值列出便于自动补全，`(string & {})` 允许范式自定义
 * 任意阶段（例如 PreThink-Plan-Execute 的 "prethink"）。
 */
export type AgentPhase =
    | "idle"
    | "plan"
    | "prethink"
    | "think"
    | "act"
    | "observe"
    | "reflect"
    | "done"
    | "error"
    | (string & {});

export type AgentStopReason = "complete" | "max_steps" | "budget" | "aborted" | "error" | "terminated";

/**
 * 单次任务执行统计：run() / submit() 一轮执行的完整度量。
 * 服务于结果呈现、预算决策与性能观测（stepCount 不再作为强制限制，而是数据）。
 */
export interface ExecutionStats {
    /** 已执行步数。 */
    stepCount: number;
    /** 各阶段执行次数（think / act / observe …）。 */
    byPhase: Record<string, number>;
    /** LLM 调用次数。 */
    llmCalls: number;
    /** 工具调用次数。 */
    toolCalls: number;
    /** 工具执行失败次数。 */
    toolErrors: number;
    /** 累计 token 用量（跨步求和）。 */
    usage: LLMUsage;
    /** 开始时间戳（ms）。 */
    startedAt: number;
    /** 结束时间戳（ms）。 */
    finishedAt: number;
    /** 总耗时（ms）。 */
    durationMs: number;
    /** 最慢单步耗时（ms）。 */
    slowestStepMs?: number;
}

/** 一步操作的声明式产物：引擎只消费这些，不直接执行。 */
export interface AgentOutput {
    /** 追加到上下文的会话消息。 */
    messages?: AgentMessage[];
    /** act 阶段声明要调用的工具。 */
    toolCalls?: ToolCall[];
    /** 写入长期记忆的记录。 */
    memory?: MemoryRecord[];
    /** 本步已完成，给出终止原因与最终答案。 */
    done?: {
        finalAnswer?: string;
        reason: AgentStopReason;
    };
    /** 本步 LLM 调用用量（运行时累加为整轮会话用量）。 */
    usage?: LLMUsage;
    metadata?: Record<string, unknown>;
}

/** 范式私有数据区（plan 列表、pending 调用、上一步观察等）。 */
export interface StateData {
    plan?: string[];
    planIndex?: number;
    pendingToolCalls?: ToolCall[];
    lastToolResults?: ToolResult[];
    lastReasoning?: string;
    lastAnswer?: string;
    /** 范式自定义字段。 */
    [key: string]: unknown;
}

export interface AgentState<P extends AgentPhase = AgentPhase> {
    phase: P;
    stepCount: number;
    data: StateData;
    stopReason?: AgentStopReason;
}

/** 一步的执行结果：执行了哪个阶段 + 流转后的状态 + 本步产物。 */
export interface AgentStep<S extends AgentState = AgentState> {
    /** 本步实际执行的阶段（流转前的 phase）。 */
    phase: AgentPhase;
    state: S;
    output: AgentOutput;
}
