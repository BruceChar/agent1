import { strict as assert } from "node:assert";
import { test } from "node:test";
import { ProviderError } from "@agent-one/core";
import { createProviderClient } from "./client.ts";
import { createDeepSeekClient } from "./deepseek.ts";

const messages = [{ id: "m1", role: "user" as const, content: [{ type: "text" as const, text: "hi" }], createdAt: 0 }];

test("ask rejects with auth ProviderError when apiKey is missing", async () => {
    const client = createDeepSeekClient({ apiKey: "" });
    await assert.rejects(
        () => client.ask({ messages }),
        (error: unknown) => error instanceof ProviderError && error.code === "auth",
    );
});

test("askStream rejects with auth ProviderError when apiKey is missing", async () => {
    const client = createDeepSeekClient({ apiKey: "" });
    await assert.rejects(
        async () => {
            for await (const _chunk of client.askStream({ messages })) {
                // noop
            }
        },
        (error: unknown) => error instanceof ProviderError && error.code === "auth",
    );
});

test("ask fails fast on unknown model before network", async () => {
    const client = createDeepSeekClient({ apiKey: "" });
    await assert.rejects(
        () => client.ask({ model: "not-a-model", messages }),
        (error: unknown) => error instanceof ProviderError && error.code === "invalid_request",
    );
});

test("client 包装：wiring 层包 createProviderClient 后事件与 stats 在失败路径上工作", async () => {
    const events: string[] = [];
    const client = createProviderClient({
        provider: createDeepSeekClient({ apiKey: "" }),
        onEvent: (event) => events.push(event.type),
    });
    await assert.rejects(() => client.ask({ messages }), ProviderError);
    assert.ok(events.includes("request"), `missing request event: ${events.join(",")}`);
    assert.ok(events.includes("error"), `missing error event: ${events.join(",")}`);
    assert.equal(client.stats.requestCount, 1);
    assert.equal(client.stats.errorCount, 1);
});
