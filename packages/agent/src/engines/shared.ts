/**
 * 范式引擎的内部共享工具与 type-state 引擎骨架（agent 包内部使用）。
 *
 * 依赖倒置：引擎只通过 EngineEffects 端口（view / ask / execute）触达运行时；
 * 写入（消息 / 记忆）由引擎在 AgentOutput 中声明，TypeStateEngine 统一提交；
 * 所有可观测变化经 AgentEvent 发射给 observers。
 */

import type {
    AgentDependencies,
    AgentEngine,
    AgentEvent,
    AgentMessage,
    AgentOutput,
    AgentPhase,
    AgentPhaseHandlers,
    AgentSpec,
    AgentState,
    AgentStateTransition,
    AgentStep,
    AgentStopReason,
    AskRequest,
    CapabilityInvokeContext,
    EngineEffects,
    EngineView,
    LLMFinishReason,
    LLMRequest,
    LLMResponse,
    LLMUsage,
    MemoryRecord,
    StateData,
    ToolCall,
    ToolResult,
    ToolSchema,
} from "@agent-one/core";
import { computeContextStats } from "../context-manager.ts";

export function randomId(): string {
    const c = (globalThis as { crypto?: { randomUUID?: () => string } }).crypto;
    if (c && typeof c.randomUUID === "function") {
        return c.randomUUID();
    }
    return `id-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;
}

/** 把任意异常归一为 Error（保留 ProviderError 等具体类型，不再退化成字符串）。 */
export function toEngineError(error: unknown): Error {
    if (error instanceof Error) {
        return error;
    }
    return new Error(String(error));
}

export function systemMessage(text: string): AgentMessage {
    return { id: randomId(), role: "system", content: [{ type: "text", text }], createdAt: Date.now() };
}

export function assistantMessage(response: LLMResponse): AgentMessage {
    const parts: AgentMessage["content"] = [];
    if (response.content) {
        parts.push({ type: "text", text: response.content });
    }
    for (const call of response.toolCalls ?? []) {
        parts.push({ type: "tool-call", call });
    }
    const message: AgentMessage = { id: randomId(), role: "assistant", content: parts, createdAt: Date.now() };
    // 思维链存入 metadata，后续轮次（尤其带 tools）由 Adapter 原样回传
    if (response.reasoning) {
        message.metadata = { reasoning: response.reasoning };
    }
    return message;
}

export function toolMessage(results: ToolResult[]): AgentMessage {
    return {
        id: randomId(),
        role: "tool",
        content: results.map((result) => ({ type: "tool-result", result })),
        createdAt: Date.now(),
    };
}

/** 组装引擎视角：模型可见消息（系统提示 + 记忆召回 + 上下文窗口）+ 白名单工具 schema。 */
export async function buildView(deps: AgentDependencies, spec: AgentSpec): Promise<EngineView> {
    const contextLimit = resolveContextLimit(deps, spec);
    const stats = computeContextStats(deps.context.messages, contextLimit);
    const view = deps.policy
        ? await deps.policy.buildView(deps.context, {
              stats,
              ...(contextLimit !== undefined ? { maxTokens: contextLimit } : {}),
              ...(spec.budget?.compressThreshold !== undefined
                  ? { compressThreshold: spec.budget.compressThreshold }
                  : {}),
          })
        : null;
    const history = view ? [...view.messages] : [...deps.context.messages];
    const system = spec.systemPrompt ? [systemMessage(spec.systemPrompt)] : [];
    const recalled = await deps.memory.recall({ sessionId: deps.context.sessionId, limit: 10 });
    const memoryMessages = recalled.map<AgentMessage>((record) => ({
        id: `memory-${record.id}`,
        role: "system",
        content: [{ type: "text", text: record.content }],
        createdAt: record.createdAt,
    }));
    return {
        messages: [...system, ...memoryMessages, ...history],
        tools: deps.capabilities.toSchemas(spec.tools),
    };
}

/** 解析上下文窗口上限：budget.contextLimit 优先，缺省取 provider 默认模型能力。 */
function resolveContextLimit(deps: AgentDependencies, spec: AgentSpec): number | undefined {
    if (spec.budget?.contextLimit !== undefined) {
        return spec.budget.contextLimit;
    }
    const modelId = deps.provider.defaultModel;
    const model = modelId ? deps.provider.models.find((m) => m.id === modelId) : undefined;
    return model?.capabilities.maxInputTokens;
}

/** 构造引擎能力句柄：只暴露 view / ask / execute 三个端口。 */
export function createEffects(
    deps: AgentDependencies,
    spec: AgentSpec,
    emit: (event: AgentEvent) => void,
): EngineEffects {
    return {
        view(): Promise<EngineView> {
            return buildView(deps, spec);
        },
        ask(request: AskRequest): Promise<LLMResponse> {
            return askModel(deps, request, emit);
        },
        execute(calls: ToolCall[]): Promise<ToolResult[]> {
            return executeToolCalls(deps, calls, emit);
        },
    };
}

/**
 * 调用模型：有观察者时走流式（逐片发 stream / reasoning 事件），
 * 无观察者时一次性补全。错误原样抛出，由 TypeStateEngine 统一兜底。
 */
async function askModel(
    deps: AgentDependencies,
    request: AskRequest,
    emit: (event: AgentEvent) => void,
): Promise<LLMResponse> {
    const llmRequest: LLMRequest = {
        messages: request.messages,
        ...(request.tools?.length ? { tools: request.tools } : {}),
        ...(request.model !== undefined ? { model: request.model } : {}),
        ...(request.maxTokens !== undefined ? { maxTokens: request.maxTokens } : {}),
        ...(request.temperature !== undefined ? { temperature: request.temperature } : {}),
        ...(request.extra ?? {}),
    };
    if (deps.signal) {
        llmRequest.signal = deps.signal;
    }

    if (deps.observers?.length) {
        return aggregateStream(deps, llmRequest, emit);
    }
    const response = await deps.provider.ask(llmRequest);
    if (response.content) {
        emit({ type: "stream", text: response.content });
    }
    if (response.reasoning) {
        emit({ type: "reasoning", text: response.reasoning });
    }
    return response;
}

/** 流式聚合：逐片发事件，同时组装完整 LLMResponse（含工具调用 / 思维链 / 用量）。 */
async function aggregateStream(
    deps: AgentDependencies,
    request: LLMRequest,
    emit: (event: AgentEvent) => void,
): Promise<LLMResponse> {
    let content = "";
    let reasoning = "";
    let usage: LLMUsage | undefined;
    let finishReason: LLMFinishReason | undefined;
    const calls = new Map<string, ToolCall>();

    for await (const chunk of deps.provider.askStream(request)) {
        if (chunk.contentDelta) {
            content += chunk.contentDelta;
            emit({ type: "stream", text: chunk.contentDelta });
        }
        if (chunk.reasoningDelta) {
            reasoning += chunk.reasoningDelta;
            emit({ type: "reasoning", text: chunk.reasoningDelta });
        }
        if (chunk.toolCallDelta) {
            const delta = chunk.toolCallDelta;
            const key = delta.id ?? delta.name ?? `call-${calls.size}`;
            const prev = calls.get(key);
            calls.set(key, {
                id: delta.id ?? prev?.id ?? key,
                name: delta.name ?? prev?.name ?? "",
                arguments: delta.arguments ?? prev?.arguments ?? {},
            });
        }
        if (chunk.finishReason) {
            finishReason = chunk.finishReason;
        }
        if (chunk.usage) {
            usage = chunk.usage;
        }
    }

    const response: LLMResponse = {
        id: `stream-${Date.now()}`,
        model: request.model ?? deps.provider.defaultModel ?? "",
        content,
        finishReason: finishReason ?? (calls.size > 0 ? "tool_calls" : "stop"),
    };
    if (calls.size > 0) {
        response.toolCalls = [...calls.values()];
    }
    if (reasoning) {
        response.reasoning = reasoning;
    }
    if (usage) {
        response.usage = usage;
    }
    return response;
}

/** 顺序执行工具调用（审批钩子生效）；单个工具失败不中断其余调用。 */
export async function executeToolCalls(
    deps: AgentDependencies,
    calls: ToolCall[],
    emit: (event: AgentEvent) => void = () => {},
): Promise<ToolResult[]> {
    const results: ToolResult[] = [];
    for (const call of calls) {
        emit({ type: "tool-call", call });
        const capability = deps.capabilities.get(call.name);
        const startedAt = Date.now();
        if (!capability) {
            const result: ToolResult = {
                callId: call.id,
                output: `unknown tool: ${call.name}`,
                isError: true,
                durationMs: 0,
            };
            results.push(result);
            emit({ type: "tool-result", result });
            continue;
        }
        if (deps.approveTool) {
            let approved = false;
            try {
                approved = await deps.approveTool(call);
            } catch {
                approved = false;
            }
            if (!approved) {
                const result: ToolResult = {
                    callId: call.id,
                    output: `tool call rejected: ${call.name}`,
                    isError: true,
                    durationMs: Date.now() - startedAt,
                };
                results.push(result);
                emit({ type: "tool-result", result });
                continue;
            }
        }
        try {
            const execCtx: CapabilityInvokeContext = { sessionId: deps.context.sessionId };
            if (deps.signal) execCtx.signal = deps.signal;
            if (deps.logger) execCtx.log = deps.logger.log;
            const toolResult = await capability.invoke(call.arguments, execCtx);
            const result: ToolResult = {
                callId: call.id,
                output: toolResult.output,
                durationMs: Date.now() - startedAt,
            };
            if (toolResult.isError !== undefined) result.isError = toolResult.isError;
            results.push(result);
            emit({ type: "tool-result", result });
        } catch (error) {
            const result: ToolResult = {
                callId: call.id,
                output: error instanceof Error ? error.message : String(error),
                durationMs: Date.now() - startedAt,
            };
            result.isError = true;
            results.push(result);
            emit({ type: "tool-result", result });
        }
    }
    return results;
}

export function toMemoryRecords(results: ToolResult[]): MemoryRecord[] {
    return results.map((result) => ({
        id: randomId(),
        type: "message" as const,
        content: typeof result.output === "string" ? result.output : JSON.stringify(result.output),
        importance: result.isError ? 1 : 0.5,
        createdAt: Date.now(),
    }));
}

/** 取一步输出中最后一条 assistant 文本（用于最终答案兜底）。 */
export function lastAssistantText(output: AgentOutput): string | undefined {
    for (const message of [...(output.messages ?? [])].reverse()) {
        if (message.role !== "assistant") continue;
        for (const part of message.content) {
            if (part.type === "text" && part.text) return part.text;
        }
    }
    return undefined;
}

export function nextLive<P extends AgentPhase>(
    phase: P,
    current: AgentState,
    data: StateData,
): AgentState<P> {
    return { phase, stepCount: current.stepCount + 1, data };
}

export function nextTerminal(
    phase: "done" | "error",
    current: AgentState,
    data: StateData,
    stopReason: AgentStopReason,
): AgentState<"done" | "error"> {
    return { phase, stepCount: current.stepCount + 1, data, stopReason };
}

/** 根据 output.done 归一化到 done / error 终止状态。 */
export function terminalFor(output: AgentOutput, current: AgentState): AgentState<"done" | "error"> {
    const reason = output.done?.reason ?? "complete";
    const finalAnswer = output.done?.finalAnswer;
    return nextTerminal(
        reason === "error" ? "error" : "done",
        current,
        { ...current.data, ...(finalAnswer ? { finalAnswer } : {}) },
        reason,
    );
}

/**
 * type-state 引擎骨架：范式只需提供 handlers（状态 → 允许的操作）
 * 与 transitions（状态 → 下一个状态），即可得到一个满足 AgentEngine 的引擎。
 *
 * 副作用纪律：handler 只通过 effects 触达 IO；产出的消息 / 记忆由本类统一提交；
 * handler 抛错统一转成 error 终止，不会泄漏到调用方。
 */
export abstract class TypeStateEngine<Live extends AgentState, S extends AgentState> implements AgentEngine<S> {
    protected readonly spec: AgentSpec;
    protected readonly deps: AgentDependencies;
    protected readonly handlers: AgentPhaseHandlers<Live>;
    protected readonly transitions: AgentStateTransition<Live, S>;
    protected readonly makeInitial: (spec: AgentSpec) => S;
    protected readonly effects: EngineEffects;
    protected current: S;
    private readonly emitEvent: (event: AgentEvent) => void;

    constructor(
        spec: AgentSpec,
        deps: AgentDependencies,
        handlers: AgentPhaseHandlers<Live>,
        transitions: AgentStateTransition<Live, S>,
        makeInitial: (spec: AgentSpec) => S,
        initialState?: AgentState,
        isLivePhase: (phase: AgentPhase) => boolean = () => true,
        emit?: (event: AgentEvent) => void,
    ) {
        this.spec = spec;
        this.deps = deps;
        this.handlers = handlers;
        this.transitions = transitions;
        this.makeInitial = makeInitial;
        this.emitEvent =
            emit ??
            ((event) => {
                for (const observer of deps.observers ?? []) {
                    observer.onEvent(event);
                }
            });
        this.effects = createEffects(deps, spec, (event) => this.emitEvent(event));
        this.current = initialState && isLivePhase(initialState.phase) ? (initialState as S) : makeInitial(spec);
    }

    get state(): S {
        return this.current;
    }

    get done(): boolean {
        return this.current.phase === "done" || this.current.phase === "error" || this.current.stopReason !== undefined;
    }

    async next(): Promise<AgentStep<S>> {
        if (this.done) {
            return { phase: this.current.phase, state: this.current, output: {} };
        }

        const phase = this.current.phase as Live["phase"];
        const handler = this.handlers[phase];
        const transition = this.transitions[phase];
        if (!handler || !transition) {
            this.current = nextTerminal("error", this.current, this.current.data, "error") as S;
            return { phase, state: this.current, output: { done: { reason: "error" } } };
        }

        const live = this.current as unknown as Extract<Live, { phase: typeof phase }>;
        let output: AgentOutput;
        try {
            output = await handler(live, this.effects);
        } catch (error) {
            // 引擎抛错 → 统一 error 终止（错误保留类型，供 run 结果透传）
            output = { done: { reason: "error" }, metadata: { error: toEngineError(error) } };
        }
        // 运行时统一提交副作用：消息进上下文、记忆进长期存储
        await this.commit(output);
        this.current = transition(live, output);
        const step: AgentStep<S> = { phase, state: this.current, output };
        this.emit({ type: "step", step });
        return step;
    }

    async reset(): Promise<void> {
        this.current = this.makeInitial(this.spec);
    }

    private async commit(output: AgentOutput): Promise<void> {
        if (output.messages?.length) {
            this.deps.context.appendMany(output.messages);
        }
        if (output.memory?.length) {
            await this.deps.memory.store(output.memory);
        }
    }

    private emit(event: AgentEvent): void {
        this.emitEvent(event);
    }
}
