/**
 * Agent: 本质是一个带有非确定性推理能力的状态机，一个目标驱动的反馈闭环，非确定性函数
 * Agent = Goal + Loop + Action + Feedback + State
 * 目标: 必须知道要达成什么
 * 感知/状态：必须知道当前环境或任务处于什么状态
 * 决策：必须根据当前状态和目标，选择下一步动作
 * 行动：必须能对环境产生因果影响
 * 反馈：必须观察行动的结果，并据此更新下一步决策
 * 终止/边界: 必须知道何时成功、失败、停止和交回人类
 * 
 * Harness: 让Agent这个反馈闭环持续稳定可靠输出的控制系统。
 */

import type { AgentAttachment, AgentMessage } from "./message.ts";
import type { AgentContext, ContextOptions } from "./context.ts";
import type { AgentMemory } from "./memory.ts";
import type { AgentStep, AgentStopReason, ExecutionStats } from "./state.ts";
import type { AgentEngine, AgentObserver, AgentParadigm } from "./loop-engine.ts";
import type { CapabilityRegistry } from "./capability.ts";
import type { MessageBus } from "./bus.ts";

/**
 * 单次执行预算：运行时统一执行（范式不再自行判断），超限即终止。
 * 默认不限步数（stepCount 是统计数据而非限制）；步数限制仅在此显式配置时生效。
 */
export interface AgentBudget {
    /** 最大步数（可选；缺省不限步，由范式自然完成或 token / 时间预算终止）。 */
    maxSteps?: number;
    /** 单次任务最大累计 token 用量。 */
    maxTokens?: number;
    /** 单次任务最大总耗时（ms）。 */
    maxTimeMs?: number;
    /** 单步最大耗时（ms）。 */
    maxStepTimeMs?: number;
    /** 上下文窗口上限（token）；缺省取 provider 默认模型能力。 */
    contextLimit?: number;
    /** 上下文使用率阈值（0-1）：超过后建议触发 ContextPolicy 压缩 / 裁剪。 */
    compressThreshold?: number;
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
    /** 执行预算（steps / tokens / time / 上下文窗口），由运行时统一执行。 */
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

/** run() 的执行结果：结果、轨迹、执行统计与终止原因。 */
export interface AgentRunResult {
    /** 最终答案；未产出（error / max_steps）时缺省。 */
    finalAnswer?: string;
    /** 执行结束后的会话消息快照。 */
    messages: AgentMessage[];
    /** 逐步执行记录（步骤事件日志）。 */
    steps: AgentStep[];
    /** 本轮执行统计（步数 / LLM 与工具调用 / 用量 / 耗时）。 */
    stats: ExecutionStats;
    stopReason: AgentStopReason;
    /** stopReason 为 "error" 时的原始错误（保留 ProviderError 等具体类型）。 */
    error?: Error;
}

export type AgentId = string;

/** Agent 生命周期（区别于范式状态 AgentState）。 */
export type AgentLifecycle = "idle" | "running" | "paused" | "waiting" | "terminated" | "error";

/** 收敛动作：外部监督者（Harness / Governor）对 Agent 施加的控制面。 */
export interface AgentControl {
    pause(): void;
    resume(): void;
    terminate(reason?: AgentStopReason): void;
}

/**
 * Agent 内核（第一公民，消息驱动的自治单元）。
 *
 * 单一职责：接收 Message → 状态转换 → 产生 Message。
 * 生命周期编排（run / submit / clone / updateProvider / updateEngine / 预算执行）
 * 由 AgentRuntime（Harness）承担，不在本接口 —— LLM Provider 也由 runtime 策略
 * 内部使用，Agent 不直接持有。
 */
export interface Agent {
    readonly id: AgentId;
    readonly spec: AgentSpec;
    /** 生命周期状态：idle / running / paused / waiting / terminated / error。 */
    readonly lifecycle: AgentLifecycle;
    readonly context: AgentContext;
    readonly memory: AgentMemory;
    /** 能力面（Tool / MCP / Function / Skill 统一注册）。 */
    readonly capabilities: CapabilityRegistry;
    /** 范式引擎：内部经 effects 使用 LLM，Agent 不直接持有 Provider。 */
    readonly runtime: AgentEngine;
    /** 唯一对外通信端口。 */
    readonly bus: MessageBus;
    readonly observers: readonly AgentObserver[];
    /** 外部监督者的收敛动作（pause / resume / terminate）。 */
    readonly control: AgentControl;

    /** 订阅运行时事件；返回退订函数。 */
    attachObserver(observer: AgentObserver): () => void;

    /** 处理一条输入消息：写入上下文 → 驱动 runtime 一轮 → 产出输出消息（可能没有）。 */
    step(stimulus: AgentMessage, options?: AgentRunOptions): Promise<AgentMessage | undefined>;

    /** 终止（等价 control.terminate()）。 */
    terminate(): Promise<void>;
}
