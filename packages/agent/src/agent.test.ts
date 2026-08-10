import { strict as assert } from "node:assert";
import { test } from "node:test";
import { createAgent } from "./agent-maker.ts";
import { createContext, createMemory, createToolRegistry, prethinkPlanExecuteParadigm } from "@agent-one/agent";
import type {
    AgentEvent,
    AgentObserver,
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

function baseDeps(provider: LLMProvider, observers: AgentObserver[] = []) {
    return {
        provider,
        context: createContext(),
        memory: createMemory(),
        tools: createToolRegistry([]),
        ...(observers.length ? { observers } : {}),
    };
}

test("createAgent 不修改调用者上下文；消息由运行时提交到 Agent 私有上下文", async () => {
    const callerContext = createContext();
    const snapshot = callerContext.snapshot();
    const agent = await createAgent({ name: "t" }, baseDeps(answeringProvider(), [{ onEvent() {} }]), {
        input: { text: "hi" },
    });

    assert.deepEqual(callerContext.snapshot(), snapshot);
    const result = await agent.run();
    assert.equal(result.stopReason, "complete");
    assert.equal(result.finalAnswer, "答案");
    assert.equal(agent.context.messages.filter((m) => m.role === "user").length, 1);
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
    const agent = await createAgent(
        { name: "t" },
        baseDeps(provider, [{ onEvent(event) { events.push(event); } }]),
    );
    const result = await agent.submit({ text: "hi" });

    assert.equal(result.finalAnswer, "答案");
    const types = events.map((e) => e.type);
    for (const expected of ["stream", "reasoning", "step", "usage", "finished"] as const) {
        assert.ok(types.includes(expected), `missing event: ${expected}`);
    }
    const finished = events.find((e) => e.type === "finished");
    assert.equal((finished as { result: { stopReason: string } }).result.stopReason, "complete");
});

test("submit 多轮：上下文累积、引擎每轮重置", async () => {
    const agent = await createAgent({ name: "t" }, baseDeps(answeringProvider(), [{ onEvent() {} }]));
    await agent.submit({ text: "one" });
    const r2 = await agent.submit({ text: "two" });
    assert.equal(r2.finalAnswer, "答案");
    assert.equal(agent.context.messages.filter((m) => m.role === "user").length, 2);
});

test("预算：maxSteps / maxTokens / maxTimeMs 由运行时统一终止", async () => {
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
    const loopTool = createToolRegistry([
        {
            name: "loop",
            description: "loop",
            async execute() {
                return { callId: "", output: "loop" };
            },
        },
    ]);
    const deps = () => ({ ...baseDeps(loopProvider), tools: loopTool });

    const bySteps = await createAgent({ name: "s", budget: { maxSteps: 3 } }, deps());
    assert.equal((await bySteps.run()).stopReason, "max_steps");

    const byTokens = await createAgent({ name: "t", budget: { maxTokens: 1 } }, deps());
    assert.equal((await byTokens.run()).stopReason, "budget");

    const byTime = await createAgent({ name: "m", budget: { maxTimeMs: 1 } }, deps());
    assert.equal((await byTime.run()).stopReason, "budget");
});

test("工具审批：拒绝返回 isError 结果，工具本体不执行", async () => {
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
    const tools = createToolRegistry([
        {
            name: "bash",
            description: "bash",
            async execute() {
                executed += 1;
                return { callId: "", output: "ok" };
            },
        },
    ]);
    const agent = await createAgent(
        { name: "t", tools: ["bash"], maxSteps: 3 },
        {
            provider: toolProvider,
            context: createContext(),
            memory: createMemory(),
            tools,
            approveTool: async () => {
                approvals += 1;
                return false;
            },
        },
    );
    await agent.run();
    assert.equal(approvals, 1);
    assert.equal(executed, 0);
    const toolMsg = agent.context.messages.find((m) => m.role === "tool");
    assert.ok(toolMsg);
    const part = toolMsg.content[0];
    assert.ok(part);
    assert.equal(part.type, "tool-result");
    assert.equal((part as { result: { isError?: boolean } }).result.isError, true);
});

test("updateEngine 中途切换范式；引擎错误统一转 error 终止", async () => {
    const agent = await createAgent({ name: "t" }, baseDeps(answeringProvider("答案"), [{ onEvent() {} }]));
    agent.updateEngine(prethinkPlanExecuteParadigm);
    const r = await agent.submit({ text: "plan" });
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
    const agent2 = await createAgent({ name: "e" }, baseDeps(boom, [{ onEvent() {} }]));
    const r2 = await agent2.run();
    assert.equal(r2.stopReason, "error");
    assert.equal(r2.error?.message, "boom");
});
