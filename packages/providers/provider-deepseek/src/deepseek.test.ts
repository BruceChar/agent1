import { strict as assert } from "node:assert";
import { test } from "node:test";
import { ProviderError } from "@agent-one/core";
import { createDeepSeekProvider } from "./deepseek.ts";

test("ask rejects with auth ProviderError when apiKey is missing", async () => {
    const provider = createDeepSeekProvider({ apiKey: "" });
    await assert.rejects(
        () => provider.ask({ messages: [{ role: "user", content: "hi" }] }),
        (error: unknown) => error instanceof ProviderError && error.code === "auth",
    );
});

test("askStream rejects with auth ProviderError when apiKey is missing", async () => {
    const provider = createDeepSeekProvider({ apiKey: "" });
    await assert.rejects(
        async () => {
            for await (const _chunk of provider.askStream({
                messages: [{ role: "user", content: "hi" }],
            })) {
                // noop
            }
        },
        (error: unknown) => error instanceof ProviderError && error.code === "auth",
    );
});

test("ask fails fast on unknown model before network when no apiKey", async () => {
    const provider = createDeepSeekProvider({ apiKey: "" });
    await assert.rejects(
        () =>
            provider.ask({
                model: "not-a-model",
                messages: [{ role: "user", content: "hi" }],
            }),
        (error: unknown) => error instanceof ProviderError && error.code === "auth",
    );
});
