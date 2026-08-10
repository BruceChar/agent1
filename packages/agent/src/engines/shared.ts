/**
 * 范式引擎的内部共享工具与 type-state 引擎骨架（agent 包内部使用）。
 */

import type {
    AgentDependencies,
    AgentEngine,
    AgentMessage,
    LLMClient,
    AgentOutput,
    AgentPhase,
    AgentPhaseHandlers,
    AgentSpec,
    AgentState,
    AgentStateTransition,
    AgentStep,
    AgentStopReason,
    AgentTool,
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
import { defaultCodec } from "./codec.ts";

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
    // 思维链存入 metadata，后续轮次（尤其带 tools）经 codec 原样回传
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

/** 组装模型可见的消息：系统提示 + 记忆召回 + 上下文窗口。 */
export async function buildView(deps: AgentDependencies, spec: AgentSpec): Promise<AgentMessage[]> {
    const view = deps.policy ? await deps.policy.buildView(deps.context) : null;
    const history = view ? [...view.messages] : [...deps.context.messages];
    const system = spec.systemPrompt ? [systemMessage(spec.systemPrompt)] : [];
    const recalled = await deps.memory.recall({ sessionId: deps.context.sessionId, limit: 10 });
    const memoryMessages = recalled.map<AgentMessage>((record) => ({
        id: `memory-${record.id}`,
        role: "system",
        content: [{ type: "text", text: record.content }],
        createdAt: record.createdAt,
    }));
    return [...system, ...memoryMessages, ...history];
}

/** 调用 LLMClient，统一处理异常（错误原样返回，引擎可依据类型决策）。 */
export async function tryAsk(
    deps: AgentDependencies,
    messages: AgentMessage[],
    tools: ToolSchema[],
): Promise<{ response?: LLMResponse; error?: Error }> {
    const codec = deps.codec ?? defaultCodec;
    const request: LLMRequest = { messages: codec.toProvider(messages), tools };
    if (deps.signal) {
        request.signal = deps.signal;
    }
    try {
        if (deps.onDelta) {
            return await tryAskStream(deps, request, deps.onDelta);
        }
        const response = await deps.provider.complete(request);
        return { response };
    } catch (error) {
        return { error: toEngineError(error) };
    }
}

/** 流式分支：逐片回调 onDelta，同时聚合出完整 LLMResponse（含工具调用）。 */
async function tryAskStream(
    deps: AgentDependencies,
    request: LLMRequest,
    onDelta: (text: string) => void,
): Promise<{ response?: LLMResponse; error?: Error }> {
    let content = "";
    let reasoning = "";
    let usage: LLMUsage | undefined;
    let finishReason: LLMFinishReason | undefined;
    const calls = new Map<string, ToolCall>();

    for await (const chunk of deps.provider.completeStream(request)) {
        if (chunk.contentDelta) {
            content += chunk.contentDelta;
            onDelta(chunk.contentDelta);
        }
        if (chunk.reasoningDelta) {
            reasoning += chunk.reasoningDelta;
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
        model: request.model ?? deps.provider.provider.defaultModel ?? "",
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
    return { response };
}

/** 顺序执行工具调用；单个工具失败不中断其余调用。 */
export async function executeToolCalls(calls: ToolCall[], deps: AgentDependencies): Promise<ToolResult[]> {
    const results: ToolResult[] = [];
    for (const call of calls) {
        const tool = deps.tools.get(call.name);
        const startedAt = Date.now();
        if (!tool) {
            results.push({ callId: call.id, output: `unknown tool: ${call.name}`, isError: true, durationMs: 0 });
            continue;
        }
        try {
            const execCtx: Parameters<AgentTool["execute"]>[1] = { sessionId: deps.context.sessionId };
            if (deps.signal) execCtx.signal = deps.signal;
            if (deps.logger) execCtx.log = deps.logger.log;
            const toolResult = await tool.execute(call.arguments, execCtx);
            const result: ToolResult = {
                callId: call.id,
                output: toolResult.output,
                durationMs: Date.now() - startedAt,
            };
            if (toolResult.isError !== undefined) result.isError = toolResult.isError;
            results.push(result);
        } catch (error) {
            const result: ToolResult = {
                callId: call.id,
                output: error instanceof Error ? error.message : String(error),
                durationMs: Date.now() - startedAt,
            };
            result.isError = true;
            results.push(result);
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
    return { phase, stepCount: current.stepCount + 1, maxSteps: current.maxSteps, data };
}

export function nextTerminal(
    phase: "done" | "error",
    current: AgentState,
    data: StateData,
    stopReason: AgentStopReason,
): AgentState<"done" | "error"> {
    return { phase, stepCount: current.stepCount + 1, maxSteps: current.maxSteps, data, stopReason };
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
 */
export abstract class TypeStateEngine<Live extends AgentState, S extends AgentState> implements AgentEngine<S> {
    protected readonly spec: AgentSpec;
    protected readonly deps: AgentDependencies;
    protected readonly handlers: AgentPhaseHandlers<Live>;
    protected readonly transitions: AgentStateTransition<Live, S>;
    protected readonly makeInitial: (spec: AgentSpec) => S;
    protected current: S;

    constructor(
        spec: AgentSpec,
        deps: AgentDependencies,
        handlers: AgentPhaseHandlers<Live>,
        transitions: AgentStateTransition<Live, S>,
        makeInitial: (spec: AgentSpec) => S,
        initialState?: AgentState,
        isLivePhase: (phase: AgentPhase) => boolean = () => true,
    ) {
        this.spec = spec;
        this.deps = deps;
        this.handlers = handlers;
        this.transitions = transitions;
        this.makeInitial = makeInitial;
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
        const output = await handler(live, this.deps);
        this.current = transition(live, output);
        return { phase, state: this.current, output };
    }

    async reset(): Promise<void> {
        this.current = this.makeInitial(this.spec);
    }
}
