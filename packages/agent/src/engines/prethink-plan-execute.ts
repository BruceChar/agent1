/**
 * PreThink-Plan-Execute 范式：
 *   prethink → plan → (act → observe)* → done
 *   prethink：先做一次快速分析，理解任务
 *   plan：生成执行计划（state.data.plan），逐条推进
 *   act：执行当前计划步（provider 决定动作，工具经 ToolRegistry 执行）
 *   observe：工具结果写入记忆，推进计划下标或终止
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
    lastAssistantText,
    nextLive,
    randomId,
    terminalFor,
    toMemoryRecords,
    toolMessage,
    tryAsk,
} from "./shared.ts";

const PLAN_PROMPT = "请把当前任务拆解为不超过 8 步的执行计划，每行一步，只输出计划本身。";

type PpeLive =
    | AgentState<"prethink">
    | AgentState<"plan">
    | AgentState<"act">
    | AgentState<"observe">;
type PpeState = PpeLive | AgentState<"done"> | AgentState<"error">;

function initialPpeState(spec: AgentSpec): PpeState {
    return { phase: "prethink", stepCount: 0, maxSteps: spec.maxSteps ?? 10, data: {} };
}

function createHandlers(spec: AgentSpec): AgentPhaseHandlers<PpeLive> {
    return {
        async prethink(_state, deps) {
            const messages = await buildView(deps, spec);
            const { response, error } = await tryAsk(deps, messages, []);
            if (!response) {
                return { done: { reason: "error" }, metadata: { error } };
            }
            const assistant = assistantMessage(response);
            deps.context.append(assistant);
            const output: AgentOutput = { messages: [assistant], metadata: { reasoning: response.reasoning } };
            if (response.usage) {
                output.usage = response.usage;
            }
            return output;
        },

        async plan(_state, deps) {
            const messages = await buildView(deps, spec);
            messages.push({
                id: randomId(),
                role: "user",
                content: [{ type: "text", text: PLAN_PROMPT }],
                createdAt: Date.now(),
            });
            const { response, error } = await tryAsk(deps, messages, []);
            if (!response) {
                return { done: { reason: "error" }, metadata: { error } };
            }
            const assistant = assistantMessage(response);
            deps.context.append(assistant);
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

        async act(state, deps) {
            const plan = state.data.plan ?? [];
            const index = state.data.planIndex ?? 0;
            const step = plan[index];
            const messages = await buildView(deps, spec);
            if (step) {
                messages.push({
                    id: randomId(),
                    role: "user",
                    content: [{ type: "text", text: `执行计划第 ${index + 1}/${plan.length} 步：${step}` }],
                    createdAt: Date.now(),
                });
            }
            const { response, error } = await tryAsk(deps, messages, deps.tools.toSchemas(spec.tools));
            if (!response) {
                return { done: { reason: "error" }, metadata: { error } };
            }
            const assistant = assistantMessage(response);
            deps.context.append(assistant);
            const output: AgentOutput = { messages: [assistant] };
            if (response.usage) {
                output.usage = response.usage;
            }
            const results = response.toolCalls?.length ? await executeToolCalls(response.toolCalls, deps) : [];
            if (results.length > 0) {
                const message = toolMessage(results);
                deps.context.append(message);
                output.messages = [assistant, message];
                output.metadata = { toolResults: results };
            }
            return output;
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
            if (current.stepCount + 1 >= current.maxSteps) {
                return terminalFor({ done: { reason: "max_steps" } }, current);
            }
            return nextLive("act", current, { ...current.data, planIndex: index + 1 });
        },
    };
}

class PrethinkPlanExecuteEngine extends TypeStateEngine<PpeLive, PpeState> {
    constructor(spec: AgentSpec, deps: AgentDependencies, initialState?: AgentState) {
        super(
            spec,
            deps,
            createHandlers(spec),
            createTransitions(),
            initialPpeState,
            initialState,
            (phase) => phase === "prethink" || phase === "plan" || phase === "act" || phase === "observe",
        );
    }
}

/** PreThink-Plan-Execute 范式。 */
export const prethinkPlanExecuteParadigm: AgentParadigm = {
    name: "prethink-plan-execute",
    create(spec, deps, options) {
        return new PrethinkPlanExecuteEngine(spec, deps, options?.initialState);
    },
};
