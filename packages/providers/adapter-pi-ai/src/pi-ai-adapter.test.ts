import { strict as assert } from "node:assert";
import { test } from "node:test";
import type { AgentMessage, LLMStreamChunk } from "@agent-one/core";
import { ProviderError } from "@agent-one/core";
import { createProviderClient } from "@agent-one/provider-client";
import {
    createModels,
    fauxAssistantMessage,
    fauxProvider,
    fauxText,
    fauxThinking,
    fauxToolCall,
} from "@earendil-works/pi-ai";
import { createPiAiBridge } from "./pi-ai-adapter.ts";

function userMsg(text: string): AgentMessage {
    return { id: `u-${text}`, role: "user", content: [{ type: "text", text }], createdAt: 0 };
}

function sysMsg(text: string): AgentMessage {
    return { id: "sys", role: "system", content: [{ type: "text", text }], createdAt: 0 };
}

/** 组装：faux provider → Models → bridge（离线，无网络）。 */
function setupBridge(responses: unknown[]) {
    const faux = fauxProvider({ provider: "faux", models: [{ id: "faux-model", input: ["text"] }] });
    const models = createModels();
    models.setProvider(faux.provider);
    faux.setResponses(responses as never);
    const bridge = createPiAiBridge({ models, providerId: "faux", defaultModel: "faux-model" });
    return { bridge, faux };
}

test("ask：文本与 usage 映射", async () => {
    const { bridge } = setupBridge([fauxAssistantMessage("hello")]);
    const res = await bridge.ask({ messages: [userMsg("hi")] });
    assert.equal(res.content, "hello");
    assert.equal(res.finishReason, "stop");
    assert.ok(res.usage && res.usage.totalTokens! > 0);
    assert.equal(res.model, "faux-model");
});

test("ask：工具调用映射（toolUse → tool_calls）", async () => {
    const { bridge } = setupBridge([
        fauxAssistantMessage(fauxToolCall("get_time", { tz: "UTC" }), { stopReason: "toolUse" }),
    ]);
    const res = await bridge.ask({ messages: [userMsg("time?")] });
    assert.equal(res.finishReason, "tool_calls");
    assert.equal(res.toolCalls?.[0]?.name, "get_time");
    assert.deepEqual(res.toolCalls?.[0]?.arguments, { tz: "UTC" });
});

test("askStream：thinking_delta → reasoningDelta、text_delta → contentDelta", async () => {
    const { bridge } = setupBridge([fauxAssistantMessage([fauxThinking("先思考"), fauxText("再回答")])]);
    const chunks: LLMStreamChunk[] = [];
    for await (const chunk of bridge.askStream({ messages: [userMsg("q")] })) {
        chunks.push(chunk);
    }
    assert.ok(
        chunks.some((c) => c.reasoningDelta === "先思考"),
        "missing reasoning delta",
    );
    assert.ok(
        chunks.some((c) => c.contentDelta === "再回答"),
        "missing content delta",
    );
    assert.ok(
        chunks.some((c) => c.finishReason === "stop"),
        "missing finishReason",
    );
});

test("askStream：toolcall_delta → index/argumentsDelta、toolcall_end → index/id/name", async () => {
    const toolCall = fauxToolCall("get_time", { tz: "UTC" });
    const { bridge } = setupBridge([fauxAssistantMessage(toolCall, { stopReason: "toolUse" })]);
    const chunks: LLMStreamChunk[] = [];
    for await (const chunk of bridge.askStream({ messages: [userMsg("time?")] })) {
        chunks.push(chunk);
    }
    const deltas = chunks.map((c) => c.toolCallDelta).filter((d): d is NonNullable<typeof d> => d !== undefined);
    assert.ok(deltas.length > 0, "missing toolCallDelta chunks");
    // 增量块：index 稳定、argumentsDelta 为 JSON 片段，拼接后可还原完整参数
    const argsJson = deltas.map((d) => d.argumentsDelta ?? "").join("");
    assert.deepEqual(JSON.parse(argsJson), { tz: "UTC" });
    // 收尾块：index / id / name 齐全
    const end = deltas[deltas.length - 1];
    assert.equal(end.index, 0);
    assert.equal(end.id, toolCall.id);
    assert.equal(end.name, "get_time");
    assert.ok(
        chunks.some((c) => c.finishReason === "tool_calls"),
        "missing finishReason",
    );
});

test("ask：parts 包含 text 与 reasoning 片段（契约约定优先字段）", async () => {
    const { bridge } = setupBridge([fauxAssistantMessage([fauxThinking("推理"), fauxText("回答")])]);
    const res = await bridge.ask({ messages: [userMsg("q")] });
    assert.deepEqual(res.parts, [
        { type: "reasoning", text: "推理" },
        { type: "text", text: "回答" },
    ]);
    assert.equal(res.reasoning, "推理");
    assert.equal(res.content, "回答");
});

test("上下文转换：system → systemPrompt、user 消息顺序保留、tools 传递", async () => {
    const { bridge } = setupBridge([
        (context: { systemPrompt?: string; messages: { role: string }[]; tools?: unknown[] }) =>
            fauxAssistantMessage(
                `sys:${context.systemPrompt ?? ""}|roles:${context.messages.map((m) => m.role).join(",")}|tools:${(context.tools ?? []).length}`,
            ),
    ]);
    const res = await bridge.ask({
        messages: [sysMsg("你是助手"), userMsg("你好"), userMsg("再见")],
        tools: [
            {
                name: "bash",
                description: "执行命令",
                parameters: {
                    type: "object",
                    properties: { command: { type: "string" } },
                    required: ["command"],
                },
            },
        ],
    });
    assert.ok(res.content!.includes("sys:你是助手"), `systemPrompt: ${res.content}`);
    assert.ok(res.content!.includes("roles:user,user"), `roles: ${res.content}`);
    assert.ok(res.content!.includes("tools:1"), `tools: ${res.content}`);
});

test("错误映射：error 事件 message → ProviderError（rate_limit）", async () => {
    const { bridge } = setupBridge([
        fauxAssistantMessage("", { stopReason: "error", errorMessage: "rate limit exceeded" }),
    ]);
    await assert.rejects(
        () => bridge.ask({ messages: [userMsg("x")] }),
        (error: unknown) => error instanceof ProviderError && error.code === "rate_limit",
    );
});

test("client 包装：事件与 stats 在失败路径上工作", async () => {
    const { bridge } = setupBridge([
        fauxAssistantMessage("", { stopReason: "error", errorMessage: "rate limit exceeded" }),
    ]);
    const events: string[] = [];
    const client = createProviderClient({ provider: bridge, onEvent: (e) => events.push(e.type) });
    await assert.rejects(() => client.ask({ messages: [userMsg("x")] }), ProviderError);
    assert.ok(events.includes("request"));
    assert.ok(events.includes("error"));
    assert.equal(client.stats.requestCount, 1);
    assert.equal(client.stats.errorCount, 1);
});
