/**
 * Agent 实现：createAgent 是唯一的创建入口（core 只定义契约，不定义工厂）。
 *
 * 用法：
 *   const agent = await createAgent(spec, deps);                    // 默认 ReAct
 *   const result = await agent.run();                               // 无参数启动，返回 AgentRunResult
 *   const result = await agent.submit({ text: "..." });             // 多轮会话：每轮提交输入并执行
 *
 * 设计要点：
 *   - Agent 拥有自己的上下文：createAgent 从调用方快照复制，之后不再修改调用者对象；
 *   - 引擎只通过 EngineEffects 端口触达运行时（见 engines/shared.ts）；
 *   - 预算（steps / tokens / time）由 run() 统一执行，范式不再自行判断；
 *   - 可观测变化经 AgentEvent 发射给 deps.observers。
 *
 * 能力：
 *   - clone()：干净上下文 + 共享 provider / tools / memory，独立执行
 *   - cloneWithContext()：复制当前上下文快照
 *   - updateProvider()：更换模型接入（LLMProvider 接口，裸 Provider 或装饰器均可）
 *   - updateEngine()：更换范式引擎
 */

import type {
    Agent,
    AgentContext,
    AgentDependencies,
    AgentEngine,
    AgentEvent,
    AgentInput,
    AgentMemory,
    AgentMessage,
    AgentParadigm,
    AgentRunOptions,
    AgentRunResult,
    AgentStep,
    AgentStopReason,
    AgentSpec,
    LLMProvider,
    LLMUsage,
    MessagePart,
} from "@agent-one/core";
import { createContext } from "./context-manager.ts";
import { defaultParadigm } from "./engines/index.ts";
import { lastAssistantText, randomId } from "./engines/shared.ts";

export interface AgentCreateOptions {
    /** 创建时注入的输入（写入 Agent 私有上下文；run() 无参数直接执行）。 */
    input?: AgentInput;
    /** 范式；缺省使用 defaultParadigm（ReAct）。 */
    paradigm?: AgentParadigm;
}

/**
 * 创建 Agent：spec（声明式）+ deps（注入的运行时组件）+ 可选 input / paradigm。
 * Agent 的上下文是调用方上下文的快照副本，此后不会修改调用者持有的对象。
 */
export async function createAgent(
    spec: AgentSpec,
    deps: AgentDependencies,
    options?: AgentCreateOptions,
): Promise<Agent> {
    const paradigm = options?.paradigm ?? defaultParadigm;
    const context = createContext(deps.context.sessionId);
    context.restore(deps.context.snapshot());
    const agentDeps: AgentDependencies = { ...deps, context };
    if (options?.input) {
        context.append(toUserMessage(options.input));
    }
    return new AgentImpl(spec, agentDeps, paradigm);
}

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

class AgentImpl implements Agent {
    readonly id: string;
    readonly spec: AgentSpec;
    provider: LLMProvider;
    readonly context: AgentContext;
    readonly memory: AgentMemory;
    engine: AgentEngine;
    private readonly deps: AgentDependencies;
    private paradigm: AgentParadigm;

    constructor(
        spec: AgentSpec,
        deps: AgentDependencies,
        paradigm: AgentParadigm,
    ) {
        this.deps = deps;
        this.paradigm = paradigm;
        this.id = spec.id ?? randomId();
        this.spec = spec;
        this.provider = deps.provider;
        this.context = deps.context;
        this.memory = deps.memory;
        this.engine = paradigm.create(spec, deps);
    }

    async run(): Promise<AgentRunResult> {
        const steps: AgentStep[] = [];
        let usage: LLMUsage | undefined;
        let stopOverride: AgentStopReason | undefined;
        const budget = this.spec.budget;
        const maxSteps = this.spec.maxSteps ?? budget?.maxSteps;
        const maxTokens = budget?.maxTokens;
        const maxTimeMs = budget?.maxTimeMs;
        const startedAt = Date.now();

        while (!this.engine.done) {
            const step = await this.engine.next();
            steps.push(step);
            if (step.output.usage) {
                usage = mergeUsage(usage, step.output.usage);
            }
            // 预算集中执行：范式不再自行判断
            if (maxSteps !== undefined && steps.length >= maxSteps) {
                stopOverride = "max_steps";
                break;
            }
            if (maxTokens !== undefined && (usage?.totalTokens ?? 0) >= maxTokens) {
                stopOverride = "budget";
                break;
            }
            if (maxTimeMs !== undefined && Date.now() - startedAt >= maxTimeMs) {
                stopOverride = "budget";
                break;
            }
            if (this.deps.signal?.aborted) {
                stopOverride = "aborted";
                break;
            }
        }

        // 最终答案：取最后一步 done.finalAnswer，缺省回退到本轮步骤产出的 assistant 文本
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

        const state = this.engine.state;
        const stopReason = stopOverride ?? state.stopReason ?? "complete";
        const result: AgentRunResult = {
            messages: [...this.context.messages],
            steps,
            stopReason,
        };
        if (finalAnswer !== undefined) result.finalAnswer = finalAnswer;
        if (usage) {
            result.usage = usage;
            this.emit({ type: "usage", usage });
        }
        if (error) result.error = error;
        this.emit({ type: "finished", result });
        if (error) {
            this.emit({ type: "error", error });
        }
        return result;
    }

    async submit(input: AgentInput, options: AgentRunOptions = {}): Promise<AgentRunResult> {
        // 每轮信号覆盖注入（不传则沿用上一次）
        if (options.signal !== undefined) this.deps.signal = options.signal;
        // 新一轮任务：引擎回到初始状态（上下文 / 记忆 / 工具保留）
        await this.engine.reset();
        this.deps.context.append(toUserMessage(input));
        return this.run();
    }

    clone(): Agent {
        return new AgentImpl(
            this.spec,
            { ...this.deps, context: createContext(this.context.sessionId) },
            this.paradigm,
        );
    }

    cloneWithContext(): Agent {
        const snapshot = this.context.snapshot();
        const context = createContext(this.context.sessionId);
        context.restore(snapshot);
        return new AgentImpl(this.spec, { ...this.deps, context }, this.paradigm);
    }

    updateProvider(provider: LLMProvider): void {
        // 换整个模型接入面：装饰器同样实现 LLMProvider，组装后注入，Agent 无感知
        this.deps.provider = provider;
        this.provider = provider;
    }

    updateEngine(paradigm: AgentParadigm): void {
        // 新范式从当前状态继续（不认识的阶段由引擎自行回退到初始状态）
        this.paradigm = paradigm;
        this.engine = paradigm.create(this.spec, this.deps, { initialState: this.engine.state });
    }

    async dispose(): Promise<void> {
        // 当前实现无外部资源；provider / engine 连接由各自实现负责。
    }

    private emit(event: AgentEvent): void {
        for (const observer of this.deps.observers ?? []) {
            observer.onEvent(event);
        }
    }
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
