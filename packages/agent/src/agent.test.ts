import { strict as assert } from "node:assert";
import { test } from "node:test";
import { createAgentRuntime } from "./agent-maker.ts";
import {
    createCapabilityRegistry,
    createContext,
    createMemory,
    createMessageBus,
    prethinkPlanExecuteParadigm,
} from "@agent-one/agent";
import type {
    AgentEvent,
    AgentObserver,
    Capability,
    LLMProvider,
    LLMResponse,
    LLMStreamChunk,
} from "@agent-one/core";

/** 流式回答 fake：contentDelta + usage + finishReason。 */
function answeringProvider(content = "答案"): LLMProvider {
    return {
        id: "fake",
        name: "Fake",
        models: [],
        async ask(): Promise<LLMResponse> {
            throw new Error("unused");
        },
        async *askStream(): AsyncIterable<LLMStreamChunk> {
            yield { contentDelta: content, usage: { totalTokens: 8 }, finishReason: "stop" };
        },
    };
}

function loopCapability(): Capability {
    return {
        definition: { name: "loop", description: "loop", kind: "tool" },
        async invoke() {
            return { callId: "", output: "loop" };
        },
    };
}

function baseDeps(provider: LLMProvider, observers: AgentObserver[] = []) {
    return {
        provider,
        context: createContext(),
        memory: createMemory(),
        capabilities: createCapabilityRegistry([]),
        bus: createMessageBus(),
        ...(observers.length ? { observers } : {}),
    };
}

test("createAgentRuntime 不修改调用者上下文；消息由内核提交到 Agent 私有上下文", async () => {
    const callerContext = createContext();
    const snapshot = callerContext.snapshot();
    const runtime = createAgentRuntime(
        { name: "t" },
        baseDeps(answeringProvider(), [{ onEvent() {} }]),
        { input: { text: "hi" } },
    );

    assert.deepEqual(callerContext.snapshot(), snapshot);
    const result = await runtime.run();
    assert.equal(result.stopReason, "complete");
    assert.equal(result.finalAnswer, "答案");
    assert.equal(runtime.agent.context.messages.filter((m) => m.role === "user").length, 1);
    assert.equal(callerContext.messages.length, 0);
});

test("事件流：stream / reasoning / step / usage / finished 全量发射", async () => {
    const events: AgentEvent[] = [];
    const provider: LLMProvider = {
        id: "fake",
        name: "Fake",
        models: [],
        async ask(): Promise<LLMResponse> {
            throw new Error("unused");
        },
        async *askStream(): AsyncIterable<LLMStreamChunk> {
            yield { contentDelta: "答", reasoningDelta: "想" };
            yield { contentDelta: "案", usage: { totalTokens: 8 }, finishReason: "stop" };
        },
    };
    const runtime = createAgentRuntime(
        { name: "t" },
        baseDeps(provider, [{ onEvent(event) { events.push(event); } }]),
    );
    const result = await runtime.submit({ text: "hi" });

    assert.equal(result.finalAnswer, "答案");
    assert.equal(result.stats.stepCount, 1);
    assert.equal(result.stats.llmCalls, 1);
    assert.equal(result.stats.usage.totalTokens, 8);
    assert.ok(result.stats.durationMs >= 0);
    const types = events.map((e) => e.type);
    for (const expected of ["stream", "reasoning", "step", "usage", "finished"] as const) {
        assert.ok(types.includes(expected), `missing event: ${expected}`);
    }
    const finished = events.find((e) => e.type === "finished");
    assert.equal((finished as { result: { stopReason: string } }).result.stopReason, "complete");
});

test("submit 多轮：上下文累积、引擎每轮重置", async () => {
    const runtime = createAgentRuntime({ name: "t" }, baseDeps(answeringProvider(), [{ onEvent() {} }]));
    await runtime.submit({ text: "one" });
    const r2 = await runtime.submit({ text: "two" });
    assert.equal(r2.finalAnswer, "答案");
    assert.equal(runtime.agent.context.messages.filter((m) => m.role === "user").length, 2);
});

test("预算：maxSteps / maxTokens / maxTimeMs 由外部 Governor 统一终止", async () => {
    const loopProvider: LLMProvider = {
        id: "loop",
        name: "Loop",
        models: [],
        async ask(): Promise<LLMResponse> {
            return {
                id: "c",
                model: "loop",
                content: null,
                finishReason: "tool_calls",
                toolCalls: [{ id: "c", name: "loop", arguments: {} }],
                usage: { totalTokens: 1 },
            };
        },
        async *askStream(): AsyncIterable<LLMStreamChunk> {
            yield { contentDelta: "", finishReason: "stop" };
        },
    };
    const deps = () => ({
        ...baseDeps(loopProvider),
        capabilities: createCapabilityRegistry([loopCapability()]),
    });

    const bySteps = createAgentRuntime({ name: "s", budget: { maxSteps: 3 } }, deps());
    assert.equal((await bySteps.run()).stopReason, "max_steps");

    const byTokens = createAgentRuntime({ name: "t", budget: { maxTokens: 1 } }, deps());
    assert.equal((await byTokens.run()).stopReason, "budget");

    const byTime = createAgentRuntime({ name: "m", budget: { maxTimeMs: 1 } }, deps());
    assert.equal((await byTime.run()).stopReason, "budget");
});

test("能力审批：拒绝返回 isError 结果，能力本体不执行", async () => {
    let executed = 0;
    let approvals = 0;
    const toolProvider: LLMProvider = {
        id: "tool",
        name: "Tool",
        models: [],
        async ask(): Promise<LLMResponse> {
            return {
                id: "c1",
                model: "tool",
                content: null,
                finishReason: "tool_calls",
                toolCalls: [{ id: "c1", name: "bash", arguments: { command: "ls" } }],
            };
        },
        async *askStream(): AsyncIterable<LLMStreamChunk> {
            yield { contentDelta: "", finishReason: "stop" };
        },
    };
    const bash: Capability = {
        definition: { name: "bash", description: "bash", kind: "tool" },
        async invoke() {
            executed += 1;
            return { callId: "", output: "ok" };
        },
    };
    const runtime = createAgentRuntime(
        { name: "t", tools: ["bash"], budget: { maxSteps: 3 } },
        {
            provider: toolProvider,
            context: createContext(),
            memory: createMemory(),
            capabilities: createCapabilityRegistry([bash]),
            bus: createMessageBus(),
            approveTool: async () => {
                approvals += 1;
                return false;
            },
        },
    );
    await runtime.run();
    assert.equal(approvals, 1);
    assert.equal(executed, 0);
    const toolMsg = runtime.agent.context.messages.find((m) => m.role === "tool");
    assert.ok(toolMsg);
    const part = toolMsg.content[0];
    assert.ok(part);
    assert.equal(part.type, "tool-result");
    assert.equal((part as { result: { isError?: boolean } }).result.isError, true);
});

test("updateEngine 中途切换范式；引擎错误统一转 error 终止", async () => {
    const runtime = createAgentRuntime(
        { name: "t" },
        baseDeps(answeringProvider("答案"), [{ onEvent() {} }]),
    );
    runtime.updateEngine(prethinkPlanExecuteParadigm);
    const r = await runtime.submit({ text: "plan" });
    assert.equal(r.stopReason, "complete");
    assert.equal(r.steps.map((s) => s.phase).join("->"), "prethink->plan->act->observe");

    const boom: LLMProvider = {
        id: "boom",
        name: "Boom",
        models: [],
        async ask(): Promise<LLMResponse> {
            throw new Error("boom");
        },
        async *askStream(): AsyncIterable<LLMStreamChunk> {
            throw new Error("boom");
        },
    };
    const runtime2 = createAgentRuntime({ name: "e" }, baseDeps(boom, [{ onEvent() {} }]));
    const r2 = await runtime2.run();
    assert.equal(r2.stopReason, "error");
    assert.equal(r2.error?.message, "boom");
});
