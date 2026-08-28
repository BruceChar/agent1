import { strict as assert } from "node:assert";
import { test } from "node:test";
import { createAgentRuntime } from "../agent-maker.ts";
import { createCapabilityRegistry, createContext, createMemory, createMessageBus } from "@agent-one/agent";
import type { LLMProvider, LLMResponse, LLMStreamChunk } from "@agent-one/core";

/** 第一轮给工具调用，第二轮给文本答案。 */
function twoPhaseProvider(): LLMProvider {
    let calls = 0;
    return {
        id: "react",
        name: "React",
        models: [],
        async ask(): Promise<LLMResponse> {
            calls += 1;
            if (calls === 1) {
                return {
                    id: "c1",
                    model: "m",
                    content: null,
                    finishReason: "tool_calls",
                    toolCalls: [{ id: "c1", name: "bash", arguments: { command: "ls" } }],
                };
            }
            return { id: "c2", model: "m", content: "完成", finishReason: "stop" };
        },
        async *askStream(): AsyncIterable<LLMStreamChunk> {
            yield { contentDelta: "完成", finishReason: "stop" };
        },
    };
}

test("ReAct 完整流转：think(工具) → act → observe → think(答案) → done", async () => {
    const tools = createCapabilityRegistry([
        {
            name: "bash",
            description: "bash",
            kind: "tool",
            async invoke() {
                return { output: "ls 输出" };
            },
        },
    ]);
    const runtime = createAgentRuntime(
        { name: "react", tools: ["bash"] },
        {
            provider: twoPhaseProvider(),
            context: createContext(),
            memory: createMemory(),
            capabilities: tools,
            bus: createMessageBus(),
        },
    );
    const result = await runtime.run();

    assert.equal(result.stopReason, "complete");
    assert.equal(result.finalAnswer, "完成");
    assert.deepEqual(
        result.steps.map((s) => s.phase),
        ["think", "act", "observe", "think"],
    );
    // 工具结果与最终答案都进了上下文
    const toolMsg = runtime.agent.context.messages.find((m) => m.role === "tool");
    assert.ok(toolMsg);
    const finalMsg = runtime.agent.context.messages.find(
        (m) => m.role === "assistant" && m.content.some((p) => p.type === "text"),
    );
    assert.ok(finalMsg);
});
