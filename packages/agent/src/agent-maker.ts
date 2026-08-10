/**
 * Agent 内核实现 + AgentRuntime（Harness）。
 *
 * 分层（消息驱动的自治单元）：
 *   - AgentImpl：内核。只做 接收 Message → 状态转换 → 产生 Message；
 *     LLM Provider 由 runtime（范式引擎）经 effects 内部使用，Agent 不直接持有；
 *     生命周期编排、预算执行、克隆、换引擎全部由外部 AgentRuntime 承担。
 *   - AgentRuntimeImpl：Harness。持有 run / submit / clone / updateProvider /
 *     updateEngine / 预算 Governor（外部监督者）/ bus 路由。
 *
 * 依赖方向：core（契约）← agent（实现）。
 */

import type {
    Agent,
    AgentBudget,
    AgentContext,
    AgentControl,
    AgentDependencies,
    AgentEngine,
    AgentEvent,
    AgentId,
    AgentInput,
    AgentLifecycle,
    AgentMemory,
    AgentMessage,
    AgentObserver,
    AgentParadigm,
    AgentRunOptions,
    AgentRunResult,
    AgentSpec,
    AgentStep,
    AgentStopReason,
    CapabilityRegistry,
    Envelope,
    ExecutionStats,
    LLMProvider,
    LLMUsage,
    MessageBus,
    MessagePart,
    ToolResult,
} from "@agent-one/core";
import { createContext } from "./context-manager.ts";
import { defaultParadigm } from "./engines/index.ts";
import { lastAssistantText, randomId, toEngineError } from "./engines/shared.ts";

/* ------------------------- MessageBus（本地实现） ------------------------- */

/** 本地内存 MessageBus：send / subscribe 语义与分布式 Transport 一致。 */
export function createMessageBus(): MessageBus {
    const handlers = new Set<(envelope: Envelope) => void>();
    return {
        send(envelope) {
            for (const handler of handlers) {
                try {
                    handler(envelope);
                } catch {
                    // 观察者异常不阻断投递
                }
            }
        },
        subscribe(handler) {
            handlers.add(handler);
            return () => {
                handlers.delete(handler);
            };
        },
    };
}

/* ------------------------- 预算 Governor（外部监督者） ------------------------- */

/**
 * 预算监督者：订阅 step 事件累积执行统计，超限时通过 control.terminate(reason)
 * 收敛 Agent。约束来自外部（Harness 注入），Agent 只暴露状态与收敛动作。
 */
export function createBudgetGovernor(budget: AgentBudget, control: AgentControl): AgentObserver {
    let stepCount = 0;
    let tokens = 0;
    let lastStepAt = Date.now();
    const startedAt = Date.now();
    return {
        onEvent(event) {
            if (event.type !== "step") return;
            stepCount += 1;
            const now = Date.now();
            const stepDuration = now - lastStepAt;
            lastStepAt = now;
            const usage = event.step.output.usage;
            if (usage?.totalTokens) {
                tokens += usage.totalTokens;
            }
            if (budget.maxSteps !== undefined && stepCount >= budget.maxSteps) {
                control.terminate("max_steps");
                return;
            }
            if (budget.maxTokens !== undefined && tokens >= budget.maxTokens) {
                control.terminate("budget");
                return;
            }
            if (budget.maxTimeMs !== undefined && now - startedAt >= budget.maxTimeMs) {
                control.terminate("budget");
                return;
            }
            if (budget.maxStepTimeMs !== undefined && stepDuration >= budget.maxStepTimeMs) {
                control.terminate("budget");
            }
        },
    };
}

/* ------------------------- 内核 Agent ------------------------- */

class AgentImpl implements Agent {
    readonly id: AgentId;
    readonly spec: AgentSpec;
    readonly context: AgentContext;
    readonly memory: AgentMemory;
    readonly capabilities: CapabilityRegistry;
    readonly bus: MessageBus;
    readonly control: AgentControl;

    private readonly deps: AgentDependencies;
    private readonly observersSet = new Set<AgentObserver>();
    private runtimeState: AgentEngine;
    private lifecycleState: AgentLifecycle = "idle";
    private terminateReason: AgentStopReason | undefined;
    private paradigm: AgentParadigm;

    constructor(spec: AgentSpec, deps: AgentDependencies, paradigm: AgentParadigm) {
        this.spec = spec;
        this.deps = deps;
        this.paradigm = paradigm;
        this.id = spec.id ?? randomId();
        this.context = deps.context;
        this.memory = deps.memory;
        this.capabilities = deps.capabilities;
        this.bus = deps.bus;
        for (const observer of deps.observers ?? []) {
            this.observersSet.add(observer);
        }
        this.control = {
            pause: () => {
                if (this.lifecycleState === "running") this.lifecycleState = "paused";
            },
            resume: () => {
                if (this.lifecycleState === "paused") this.lifecycleState = "idle";
            },
            terminate: (reason) => {
                this.terminateReason = reason ?? "terminated";
                if (this.lifecycleState !== "terminated") this.lifecycleState = "terminated";
            },
        };
        this.runtimeState = paradigm.create(spec, deps, { emit: (event) => this.emit(event) });
    }

    get lifecycle(): AgentLifecycle {
        return this.lifecycleState;
    }

    get runtime(): AgentEngine {
        return this.runtimeState;
    }

    get observers(): readonly AgentObserver[] {
        return [...this.observersSet];
    }

    attachObserver(observer: AgentObserver): () => void {
        this.observersSet.add(observer);
        return () => {
            this.observersSet.delete(observer);
        };
    }

    async step(stimulus?: AgentMessage, options: AgentRunOptions = {}): Promise<AgentMessage | undefined> {
        if (this.lifecycleState === "terminated") return undefined;
        if (options.signal !== undefined) this.deps.signal = options.signal;
        if (this.lifecycleState === "paused") return undefined;

        this.lifecycleState = "running";
        this.terminateReason = undefined;
        if (stimulus) {
            this.context.append(stimulus);
        }
        await this.runtimeState.reset();

        const steps: AgentStep[] = [];
        const stats: ExecutionStats = {
            stepCount: 0,
            byPhase: {},
            llmCalls: 0,
            toolCalls: 0,
            toolErrors: 0,
            usage: {},
            startedAt: Date.now(),
            finishedAt: 0,
            durationMs: 0,
        };
        let stopOverride: AgentStopReason | undefined;

        while (!this.runtimeState.done) {
            // 外部监督者（Governor / 宿主）的收敛动作在此生效
            if (this.lifecycle === "terminated" || this.lifecycle === "paused") break;
            const stepStart = Date.now();
            const step = await this.runtimeState.next();
            const stepDuration = Date.now() - stepStart;
            steps.push(step);
            stats.stepCount = steps.length;
            stats.byPhase[step.phase] = (stats.byPhase[step.phase] ?? 0) + 1;
            if (stats.slowestStepMs === undefined || stepDuration > stats.slowestStepMs) {
                stats.slowestStepMs = stepDuration;
            }
            if (step.output.usage) {
                stats.llmCalls += 1;
                stats.usage = mergeUsage(stats.usage, step.output.usage);
            }
            const toolResults = step.output.metadata?.toolResults as ToolResult[] | undefined;
            if (toolResults?.length) {
                stats.toolCalls += toolResults.length;
                stats.toolErrors += toolResults.filter((result) => result.isError).length;
            }
            if (this.deps.signal?.aborted) {
                stopOverride = "aborted";
                break;
            }
        }
        stats.finishedAt = Date.now();
        stats.durationMs = stats.finishedAt - stats.startedAt;

        let finalAnswer: string | undefined;
        let error: Error | undefined;
        for (const step of steps) {
            if (step.output.done?.finalAnswer) {
                finalAnswer = step.output.done.finalAnswer;
            }
            const stepError = step.output.metadata?.error;
            if (stepError instanceof Error) {
                error = stepError;
            }
        }
        if (finalAnswer === undefined) {
            const runMessages = steps.flatMap((step) => step.output.messages ?? []);
            finalAnswer = lastAssistantText({ messages: runMessages });
        }

        const stopReason: AgentStopReason =
            this.terminateReason ?? stopOverride ?? this.runtimeState.state.stopReason ?? "complete";
        const result: AgentRunResult = {
            messages: [...this.context.messages],
            steps,
            stats,
            stopReason,
        };
        if (finalAnswer !== undefined) result.finalAnswer = finalAnswer;
        if (error) result.error = error;

        this.lifecycleState =
            this.lifecycle === "terminated"
                ? "terminated"
                : this.lifecycle === "paused"
                  ? "paused"
                  : "idle";
        this.emit({ type: "usage", usage: stats.usage });
        this.emit({ type: "finished", result });
        if (error) {
            this.emit({ type: "error", error });
        }

        if (finalAnswer !== undefined) {
            return {
                id: randomId(),
                role: "assistant",
                content: [{ type: "text", text: finalAnswer }],
                createdAt: Date.now(),
            };
        }
        return undefined;
    }

    async terminate(): Promise<void> {
        this.control.terminate();
    }

    /** 仅供 Harness 内部调用：更换范式引擎（当前状态移交新引擎）。 */
    setParadigm(paradigm: AgentParadigm): void {
        this.paradigm = paradigm;
        this.runtimeState = paradigm.create(this.spec, this.deps, {
            initialState: this.runtimeState.state,
            emit: (event) => this.emit(event),
        });
    }

    private emit(event: AgentEvent): void {
        for (const observer of this.observersSet) {
            try {
                observer.onEvent(event);
            } catch {
                // 观察者异常不阻断执行
            }
        }
    }
}

/* ------------------------- Harness（AgentRuntime） ------------------------- */

export interface AgentRuntime {
    readonly agent: Agent;
    readonly bus: MessageBus;
    /** 提交输入并执行一轮（写入上下文 → step）。 */
    submit(input: AgentInput, options?: AgentRunOptions): Promise<AgentRunResult>;
    /** 无新输入启动：直接驱动当前上下文一轮。 */
    run(options?: AgentRunOptions): Promise<AgentRunResult>;
    /** 更换模型接入（Agent 无感知；effects 每次读取 deps.provider）。 */
    updateProvider(provider: LLMProvider): void;
    /** 更换范式引擎（当前状态移交新引擎）。 */
    updateEngine(paradigm: AgentParadigm): void;
    /** 克隆：干净上下文，共享能力 / memory / provider / bus。 */
    clone(): AgentRuntime;
    cloneWith?(): AgentRuntime;
    /** 克隆：复制当前上下文快照。 */
    cloneWithContext(): AgentRuntime;
    /** 启动消息路由：订阅 bus，把发给本 Agent 的消息喂给 step，回复发送方。 */
    startRouting(): void;
    dispose(): Promise<void>;
}

export interface AgentRuntimeOptions {
    /** 创建时注入的输入（写入 Agent 私有上下文）。 */
    input?: AgentInput;
    /** 范式；缺省 defaultParadigm（ReAct）。 */
    paradigm?: AgentParadigm;
}

/**
 * 创建 AgentRuntime（Harness）：Agent 内核 + 私有上下文副本 + 预算 Governor。
 * 不修改调用者持有的上下文对象。
 */
export function createAgentRuntime(
    spec: AgentSpec,
    deps: AgentDependencies,
    options: AgentRuntimeOptions = {},
): AgentRuntime {
    return new AgentRuntimeImpl(spec, deps, options);
}

class AgentRuntimeImpl implements AgentRuntime {
    readonly agent: AgentImpl;
    readonly deps: AgentDependencies;
    private readonly paradigm: AgentParadigm;

    constructor(spec: AgentSpec, deps: AgentDependencies, options: AgentRuntimeOptions = {}) {
        this.paradigm = options.paradigm ?? defaultParadigm;
        const context = createContext(deps.context.sessionId);
        context.restore(deps.context.snapshot());
        this.deps = { ...deps, context };
        if (options.input) {
            context.append(toUserMessage(options.input));
        }
        this.agent = new AgentImpl(spec, this.deps, this.paradigm);
        // 预算由外部 Governor 施加：Agent 只暴露状态与收敛动作
        if (spec.budget) {
            this.agent.attachObserver(createBudgetGovernor(spec.budget, this.agent.control));
        }
    }

    get bus(): MessageBus {
        return this.agent.bus;
    }

    async submit(input: AgentInput, options?: AgentRunOptions): Promise<AgentRunResult> {
        return this.capture(() => this.agent.step(toUserMessage(input), options));
    }

    async run(options?: AgentRunOptions): Promise<AgentRunResult> {
        return this.capture(() => this.agent.step(undefined, options));
    }

    updateProvider(provider: LLMProvider): void {
        this.deps.provider = provider;
    }

    updateEngine(paradigm: AgentParadigm): void {
        this.agent.setParadigm(paradigm);
    }

    clone(): AgentRuntime {
        return new AgentRuntimeImpl(
            this.agent.spec,
            { ...this.deps, context: createContext(this.agent.context.sessionId) },
            { paradigm: this.paradigm },
        );
    }

    cloneWithContext(): AgentRuntime {
        const snapshot = this.agent.context.snapshot();
        const context = createContext(this.agent.context.sessionId);
        context.restore(snapshot);
        return new AgentRuntimeImpl(
            this.agent.spec,
            { ...this.deps, context },
            { paradigm: this.paradigm },
        );
    }

    startRouting(): void {
        this.bus.subscribe((envelope) => {
            if (envelope.to && envelope.to !== this.agent.id) return;
            void this.agent.step(envelope.message).then((output) => {
                if (output && envelope.from) {
                    this.bus.send({
                        id: randomId(),
                        from: this.agent.id,
                        to: envelope.from,
                        message: output,
                        timestamp: Date.now(),
                    });
                }
            });
        });
    }

    async dispose(): Promise<void> {
        // 当前实现无外部资源；provider / engine 连接由各自实现负责。
    }

    /** 执行一轮并捕获内核 finished 事件携带的 AgentRunResult。 */
    private capture(execute: () => Promise<AgentMessage | undefined>): Promise<AgentRunResult> {
        return new Promise((resolve, reject) => {
            let result: AgentRunResult | undefined;
            const unsubscribe = this.agent.attachObserver({
                onEvent(event) {
                    if (event.type === "finished") {
                        result = event.result;
                    }
                },
            });
            execute().then(
                () => {
                    unsubscribe();
                    if (result) {
                        resolve(result);
                    } else {
                        reject(new Error("agent step finished without result"));
                    }
                },
                (error: unknown) => {
                    unsubscribe();
                    reject(error instanceof Error ? error : toEngineError(error));
                },
            );
        });
    }
}

/* ------------------------- 工具函数 ------------------------- */

function toUserMessage(input: AgentInput): AgentMessage {
    const content: MessagePart[] = [{ type: "text", text: input.text }];
    if (input.attachments?.length) {
        content.push(...input.attachments);
    }
    return {
        id: randomId(),
        role: "user",
        content,
        createdAt: Date.now(),
    };
}

/** 把多步用量累加为整轮会话用量（prompt / completion / total 分别求和）。 */
function mergeUsage(acc: LLMUsage | undefined, next: LLMUsage): LLMUsage {
    const out: LLMUsage = {};
    if (acc?.promptTokens != null || next.promptTokens != null) {
        out.promptTokens = (acc?.promptTokens ?? 0) + (next.promptTokens ?? 0);
    }
    if (acc?.completionTokens != null || next.completionTokens != null) {
        out.completionTokens = (acc?.completionTokens ?? 0) + (next.completionTokens ?? 0);
    }
    if (acc?.totalTokens != null || next.totalTokens != null) {
        out.totalTokens = (acc?.totalTokens ?? 0) + (next.totalTokens ?? 0);
    }
    return out;
}
