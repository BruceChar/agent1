/**
 * PreThink-Plan-Execute 范式：
 *   prethink → plan → (act → observe)* → done
 *   prethink：先做一次快速分析，理解任务
 *   plan：生成执行计划（state.data.plan），逐条推进
 *   act：执行当前计划步（ask 决定动作 → execute 经工具注册表执行）
 *   observe：工具结果写入记忆，推进计划下标或终止
 *
 * 副作用纪律：消息 / 记忆经 AgentOutput 声明，由 TypeStateEngine 统一提交。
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
    lastAssistantText,
    nextLive,
    randomId,
    terminalFor,
    toMemoryRecords,
    toolMessage,
} from "./shared.ts";

const PLAN_PROMPT = "请把当前任务拆解为不超过 8 步的执行计划，每行一步，只输出计划本身。";

type PpeLive =
    | AgentState<"prethink">
    | AgentState<"plan">
    | AgentState<"act">
    | AgentState<"observe">;
type PpeState = PpeLive | AgentState<"done"> | AgentState<"error">;

function initialPpeState(spec: AgentSpec): PpeState {
    return { phase: "prethink", stepCount: 0, data: {} };
}

function createHandlers(spec: AgentSpec): AgentPhaseHandlers<PpeLive> {
    return {
        async prethink(_state, effects) {
            const { messages } = await effects.view();
            const response = await effects.ask({ messages, tools: [] });
            const assistant = assistantMessage(response);
            const output: AgentOutput = { messages: [assistant], metadata: { reasoning: response.reasoning } };
            if (response.usage) {
                output.usage = response.usage;
            }
            return output;
        },

        async plan(_state, effects) {
            const { messages } = await effects.view();
            messages.push({
                id: randomId(),
                role: "user",
                content: [{ type: "text", text: PLAN_PROMPT }],
                createdAt: Date.now(),
            });
            const response = await effects.ask({ messages, tools: [] });
            const assistant = assistantMessage(response);
            const plan = (response.content ?? "")
                .split("\n")
                .map((line) => line.trim().replace(/^\s*[\d一二三四五六七八九十]+[.、)]\s*/, ""))
                .filter((line) => line.length > 0)
                .slice(0, 8);
            const output: AgentOutput = {
                messages: [assistant],
                metadata: { plan: plan.length > 0 ? plan : ["完成当前任务"] },
            };
            if (response.usage) {
                output.usage = response.usage;
            }
            return output;
        },

        async act(state, effects) {
            const { messages, tools } = await effects.view();
            const plan = state.data.plan ?? [];
            const index = state.data.planIndex ?? 0;
            const step = plan[index];
            if (step) {
                messages.push({
                    id: randomId(),
                    role: "user",
                    content: [{ type: "text", text: `执行计划第 ${index + 1}/${plan.length} 步：${step}` }],
                    createdAt: Date.now(),
                });
            }
            const response = await effects.ask({ messages, tools });
            const assistant = assistantMessage(response);
            const output: AgentOutput = { messages: [assistant] };
            if (response.usage) {
                output.usage = response.usage;
            }
            const results = response.toolCalls?.length ? await effects.execute(response.toolCalls) : [];
            if (results.length > 0) {
                const message = toolMessage(results);
                output.messages = [assistant, message];
                output.metadata = { toolResults: results };
            }
            return output;
        },

        async observe(state) {
            const results = state.data.lastToolResults ?? [];
            if (results.length === 0) return {};
            return { memory: toMemoryRecords(results) };
        },
    };
}

function createTransitions(): AgentStateTransition<PpeLive, PpeState> {
    return {
        prethink(current, output) {
            if (output.done) return terminalFor(output, current);
            return nextLive("plan", current, current.data);
        },
        plan(current, output) {
            if (output.done) return terminalFor(output, current);
            return nextLive("act", current, {
                ...current.data,
                plan: (output.metadata?.plan as string[] | undefined) ?? [],
                planIndex: 0,
            });
        },
        act(current, output) {
            if (output.done) return terminalFor(output, current);
            const answer = lastAssistantText(output);
            return nextLive("observe", current, {
                ...current.data,
                lastToolResults: (output.metadata?.toolResults as ToolResult[] | undefined) ?? [],
                ...(answer ? { lastAnswer: answer } : {}),
            });
        },
        observe(current) {
            const plan = current.data.plan ?? [];
            const index = current.data.planIndex ?? 0;
            if (index + 1 >= plan.length) {
                const done = current.data.lastAnswer
                    ? { reason: "complete" as const, finalAnswer: current.data.lastAnswer }
                    : { reason: "complete" as const };
                return terminalFor({ done }, current);
            }
            // 步数 / token / 时间预算由运行时统一执行，范式不再自行判断
            return nextLive("act", current, { ...current.data, planIndex: index + 1 });
        },
    };
}

class PrethinkPlanExecuteEngine extends TypeStateEngine<PpeLive, PpeState> {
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
            initialPpeState,
            initialState,
            (phase) => phase === "prethink" || phase === "plan" || phase === "act" || phase === "observe",
            emit,
        );
    }
}

/** PreThink-Plan-Execute 范式。 */
export const prethinkPlanExecuteParadigm: AgentParadigm = {
    name: "prethink-plan-execute",
    create(spec, deps, options) {
        return new PrethinkPlanExecuteEngine(spec, deps, options?.initialState, options?.emit);
    },
};
