import { strict as assert } from "node:assert";
import { test } from "node:test";
import {
    computeContextStats,
    createAgentRuntime,
    createCapabilityRegistry,
    createContext,
    createMemory,
    createMessageBus,
    estimateTokens,
    tailWindowPolicy,
} from "@agent-one/agent";
import type { AgentMessage, Capability, LLMProvider, LLMResponse, LLMStreamChunk } from "@agent-one/core";

/** 第一轮工具调用（带 usage），第二轮文本答案（带 usage）。 */
function toolThenAnswerProvider(): LLMProvider {
    let calls = 0;
    return {
        id: "stats",
        name: "Stats",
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
                    usage: { promptTokens: 2, completionTokens: 3, totalTokens: 5 },
                };
            }
            return {
                id: "c2",
                model: "m",
                content: "完成",
                finishReason: "stop",
                usage: { promptTokens: 4, completionTokens: 4, totalTokens: 8 },
            };
        },
        async *askStream(): AsyncIterable<LLMStreamChunk> {
            yield { contentDelta: "完成", finishReason: "stop" };
        },
    };
}

test("ExecutionStats：步数 / 阶段分布 / LLM 与工具调用 / 用量 / 耗时", async () => {
    const bash: Capability = {
        definition: { name: "bash", description: "bash", kind: "tool" },
        async invoke() {
            return { callId: "", output: "ls 输出" };
        },
    };
    const runtime = createAgentRuntime(
        { name: "stats", tools: ["bash"] },
        {
            provider: toolThenAnswerProvider(),
            context: createContext(),
            memory: createMemory(),
            capabilities: createCapabilityRegistry([bash]),
            bus: createMessageBus(),
        },
    );
    const result = await runtime.run();

    assert.equal(result.stopReason, "complete");
    const stats = result.stats;
    assert.equal(stats.stepCount, 4); // think / act / observe / think
    assert.deepEqual(stats.byPhase, { think: 2, act: 1, observe: 1 });
    assert.equal(stats.llmCalls, 2);
    assert.equal(stats.toolCalls, 1);
    assert.equal(stats.toolErrors, 0);
    assert.equal(stats.usage.totalTokens, 13); // 5 + 8
    assert.ok(stats.durationMs >= 0);
    assert.ok(stats.slowestStepMs !== undefined);
    assert.ok(stats.finishedAt >= stats.startedAt);
});

test("ContextStats：消息数 / token 估算 / 窗口上限 / 使用率 / 角色分布", () => {
    const messages: AgentMessage[] = [
        { id: "1", role: "system", content: [{ type: "text", text: "你是助手" }], createdAt: 0 },
        { id: "2", role: "user", content: [{ type: "text", text: "你好" }], createdAt: 1 },
        { id: "3", role: "assistant", content: [{ type: "text", text: "hello world" }], createdAt: 2 },
    ];
    const stats = computeContextStats(messages, 100);

    assert.equal(stats.messageCount, 3);
    assert.equal(stats.maxTokens, 100);
    assert.equal(stats.byRole.user, 1);
    assert.equal(stats.byRole.system, 1);
    assert.equal(stats.byRole.assistant, 1);
    assert.ok(stats.tokenEstimate > 0);
    assert.equal(estimateTokens(messages), stats.tokenEstimate);
    assert.ok(stats.usageRatio !== undefined && stats.usageRatio > 0 && stats.usageRatio < 1);
    assert.equal(stats.estimator, "heuristic");
});

test("tailWindowPolicy：上下文超限时以 stats 为依据裁剪（保留系统 + 最近消息）", async () => {
    const context = createContext();
    context.append({ id: "sys", role: "system", content: [{ type: "text", text: "系统提示" }], createdAt: 0 });
    const many: AgentMessage[] = Array.from({ length: 50 }, (_, i) => ({
        id: `m${i}`,
        role: "user" as const,
        content: [{ type: "text" as const, text: `消息 ${i}` }],
        createdAt: i + 1,
    }));
    context.appendMany(many);

    const policy = tailWindowPolicy({ keepMessages: 10 });
    const stats = computeContextStats(context.messages, 100);
    const view = await policy.buildView(context, { stats, maxTokens: 100 });

    assert.equal(view.truncated, true);
    assert.ok(view.messages.length <= 11); // 系统 + 最近 10 条
    assert.equal(view.messages[0]?.role, "system");
    assert.ok(view.messages.some((m) => m.id === "m49"));
});
