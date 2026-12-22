import { strict as assert } from "node:assert";
import { test } from "node:test";
import { createAgentRuntime } from "../agent-maker.ts";
import {
    createCapabilityRegistry,
    createContext,
    createMemory,
    createMessageBus,
    prethinkPlanExecuteParadigm,
} from "@agent-one/agent";
import type { LLMProvider, LLMResponse, LLMStreamChunk } from "@agent-one/core";

function ppeProvider(): LLMProvider {
    let calls = 0;
    return {
        id: "ppe",
        name: "Ppe",
        models: [],
        async ask(): Promise<LLMResponse> {
            calls += 1;
            if (calls === 1) return { id: "p1", model: "m", content: "先分析", finishReason: "stop" };
            if (calls === 2) return { id: "p2", model: "m", content: "1. 第一步\n2. 第二步", finishReason: "stop" };
            return { id: "p3", model: "m", content: "执行完成", finishReason: "stop" };
        },
        async *askStream(): AsyncIterable<LLMStreamChunk> {
            yield { contentDelta: "执行完成", finishReason: "stop" };
        },
    };
}

test("PreThink-Plan-Execute 完整流转：prethink → plan → act → observe → done", async () => {
    const runtime = createAgentRuntime(
        { name: "ppe" },
        {
            provider: ppeProvider(),
            context: createContext(),
            memory: createMemory(),
            capabilities: createCapabilityRegistry([]),
            bus: createMessageBus(),
        },
        { paradigm: prethinkPlanExecuteParadigm },
    );
    const result = await runtime.run();

    assert.equal(result.stopReason, "complete");
    assert.equal(result.finalAnswer, "执行完成");
    // 计划两步 → prethink / plan / act / observe / act / observe
    assert.deepEqual(
        result.steps.map((s) => s.phase),
        ["prethink", "plan", "act", "observe", "act", "observe"],
    );
});
