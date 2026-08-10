/**
 * ReAct 范式：think → act → observe → think … → done
 *   think：view（窗口 + 记忆）→ ask（provider 推理），产出 assistant 消息与工具调用声明
 *   act：execute（审批钩子生效），产出工具结果消息
 *   observe：工具结果折叠为记忆记录
 *
 * 副作用纪律：消息 / 记忆经 AgentOutput 声明，由 TypeStateEngine 统一提交；
 * 终止（done / error / max_steps）由 output.done 或运行时预算决定。
 */

import type {
    AgentDependencies,
    AgentEvent,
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
    nextLive,
    terminalFor,
    toMemoryRecords,
    toolMessage,
} from "./shared.ts";

type ReactLive = AgentState<"think"> | AgentState<"act"> | AgentState<"observe">;
type ReactState = ReactLive | AgentState<"done"> | AgentState<"error">;

function initialReactState(spec: AgentSpec): ReactState {
    return { phase: "think", stepCount: 0, data: {} };
}

function createHandlers(spec: AgentSpec): AgentPhaseHandlers<ReactLive> {
    return {
        async think(_state, effects) {
            const { messages, tools } = await effects.view();
            const response = await effects.ask({ messages, tools });
            const assistant = assistantMessage(response);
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

        async act(state, effects) {
            const results = await effects.execute(state.data.pendingToolCalls ?? []);
            const message = toolMessage(results);
            return { messages: [message], metadata: { toolResults: results } };
        },

        async observe(state) {
            const results = state.data.lastToolResults ?? [];
            if (results.length === 0) return {};
            return { memory: toMemoryRecords(results) };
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
            // 步数 / token / 时间预算由运行时统一执行，范式不再自行判断
            return nextLive("think", current, current.data);
        },
    };
}

class ReactEngineImpl extends TypeStateEngine<ReactLive, ReactState> {
    constructor(
        spec: AgentSpec,
        deps: AgentDependencies,
        initialState?: AgentState,
        emit?: (event: AgentEvent) => void,
    ) {
        super(
            spec,
            deps,
            createHandlers(spec),
            createTransitions(),
            initialReactState,
            initialState,
            (phase) => phase === "think" || phase === "act" || phase === "observe",
            emit,
        );
    }
}

/** ReAct 范式：默认引擎。 */
export const reactParadigm: AgentParadigm = {
    name: "react",
    create(spec, deps, options) {
        return new ReactEngineImpl(spec, deps, options?.initialState, options?.emit);
    },
};
