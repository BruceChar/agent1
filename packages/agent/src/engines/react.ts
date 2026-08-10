/**
 * ReAct 范式：think → act → observe → think … → done
 *   think：窗口 + 记忆 → provider 推理，产出 assistant 消息与工具调用
 *   act：执行 pendingToolCalls（经 ToolRegistry）
 *   observe：工具结果写入长期记忆，检查步数上限后回到 think 或终止
 */

import type {
    AgentDependencies,
    AgentOutput,
    AgentParadigm,
    AgentPhaseHandlers,
    AgentSpec,
    AgentState,
    AgentStateTransition,
    ToolResult,
} from "@agent-one/core";
import {
    TypeStateEngine,
    assistantMessage,
    buildView,
    executeToolCalls,
    nextLive,
    terminalFor,
    toMemoryRecords,
    toolMessage,
    tryAsk,
} from "./shared.ts";

type ReactLive = AgentState<"think"> | AgentState<"act"> | AgentState<"observe">;
type ReactState = ReactLive | AgentState<"done"> | AgentState<"error">;

function initialReactState(spec: AgentSpec): ReactState {
    return { phase: "think", stepCount: 0, maxSteps: spec.maxSteps ?? 10, data: {} };
}

function createHandlers(spec: AgentSpec): AgentPhaseHandlers<ReactLive> {
    return {
        async think(_state, deps) {
            const messages = await buildView(deps, spec);
            const { response, error } = await tryAsk(deps, messages, deps.tools.toSchemas(spec.tools));
            if (!response) {
                return { done: { reason: "error" }, metadata: { error } };
            }
            const assistant = assistantMessage(response);
            deps.context.append(assistant);
            const output: AgentOutput = {
                messages: [assistant],
                metadata: { reasoning: response.reasoning },
            };
            if (response.usage) {
                output.usage = response.usage;
            }
            if (response.toolCalls?.length) {
                output.toolCalls = response.toolCalls;
            } else {
                output.done = response.content
                    ? { finalAnswer: response.content, reason: "complete" }
                    : { reason: "complete" };
            }
            return output;
        },

        async act(state, deps) {
            const results = await executeToolCalls(state.data.pendingToolCalls ?? [], deps);
            const message = toolMessage(results);
            deps.context.append(message);
            return { messages: [message], metadata: { toolResults: results } };
        },

        async observe(state, deps) {
            const results = state.data.lastToolResults ?? [];
            if (results.length === 0) return {};
            const records = toMemoryRecords(results);
            await deps.memory.store(records);
            return { memory: records };
        },
    };
}

function createTransitions(): AgentStateTransition<ReactLive, ReactState> {
    return {
        think(current, output) {
            if (output.done) return terminalFor(output, current);
            return nextLive("act", current, { ...current.data, pendingToolCalls: output.toolCalls ?? [] });
        },
        act(current, output) {
            return nextLive("observe", current, {
                ...current.data,
                lastToolResults: (output.metadata?.toolResults as ToolResult[] | undefined) ?? [],
            });
        },
        observe(current) {
            if (current.stepCount + 1 >= current.maxSteps) {
                return terminalFor({ done: { reason: "max_steps" } }, current);
            }
            return nextLive("think", current, current.data);
        },
    };
}

class ReactEngine extends TypeStateEngine<ReactLive, ReactState> {
    constructor(spec: AgentSpec, deps: AgentDependencies, initialState?: AgentState) {
        super(
            spec,
            deps,
            createHandlers(spec),
            createTransitions(),
            initialReactState,
            initialState,
            (phase) => phase === "think" || phase === "act" || phase === "observe",
        );
    }
}

/** ReAct 范式：默认引擎。 */
export const reactParadigm: AgentParadigm = {
    name: "react",
    create(spec, deps, options) {
        return new ReactEngine(spec, deps, options?.initialState);
    },
};
