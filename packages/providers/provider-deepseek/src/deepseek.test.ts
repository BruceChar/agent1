import { strict as assert } from "node:assert";
import { test } from "node:test";
import { deepseekProvider } from "./deepseek.ts";

test("ask returns model_not_found for unknown models without calling the network", async () => {
    const response = await deepseekProvider.ask({
        model: "not-a-model",
        messages: [{ role: "user", content: "hi" }],
    });
    assert.equal(response.error?.code, "model_not_found");
});

test("ask rejects tool calls on deepseek-reasoner", async () => {
    const response = await deepseekProvider.ask({
        model: "deepseek-reasoner",
        messages: [{ role: "user", content: "hi" }],
        tools: [{ name: "bash", description: "run a shell command" }],
    });
    assert.equal(response.error?.code, "unsupported_request");
});

const hasRealKey = process.env.DEEPSEEK_API_KEY !== undefined && process.env.DEEPSEEK_API_KEY !== "";

test(
    "ask resolves the default model when model is omitted",
    { skip: hasRealKey },
    async () => {
        const response = await deepseekProvider.ask({ messages: [{ role: "user", content: "hi" }] });
        // 缺省模型 deepseek-chat 合法：无 key 时报 missing_api_key 而不是 model_not_found
        assert.equal(response.error?.code, "missing_api_key");
    },
);

test(
    "ask returns missing_api_key when DEEPSEEK_API_KEY is not set",
    { skip: hasRealKey },
    async () => {
        const previous = process.env.DEEPSEEK_API_KEY;
        delete process.env.DEEPSEEK_API_KEY;
        try {
            const response = await deepseekProvider.ask({
                messages: [{ role: "user", content: "hi" }],
            });
            assert.equal(response.error?.code, "missing_api_key");
        } finally {
            if (previous !== undefined) {
                process.env.DEEPSEEK_API_KEY = previous;
            } else {
                delete process.env.DEEPSEEK_API_KEY;
            }
        }
    },
);

test(
    "askSimple throws when DEEPSEEK_API_KEY is not set",
    { skip: hasRealKey },
    async () => {
        const previous = process.env.DEEPSEEK_API_KEY;
        delete process.env.DEEPSEEK_API_KEY;
        try {
            await assert.rejects(() => deepseekProvider.askSimple("hi"), /DEEPSEEK_API_KEY/);
        } finally {
            if (previous !== undefined) {
                process.env.DEEPSEEK_API_KEY = previous;
            } else {
                delete process.env.DEEPSEEK_API_KEY;
            }
        }
    },
);

test(
    "askStream yields an error chunk when DEEPSEEK_API_KEY is not set",
    { skip: hasRealKey },
    async () => {
        const previous = process.env.DEEPSEEK_API_KEY;
        delete process.env.DEEPSEEK_API_KEY;
        try {
            const chunks: { error?: { code?: string } }[] = [];
            for await (const chunk of deepseekProvider.askStream({
                messages: [{ role: "user", content: "hi" }],
            })) {
                chunks.push(chunk);
            }
            assert.equal(chunks.length, 1);
            assert.equal(chunks[0]?.error?.code, "missing_api_key");
        } finally {
            if (previous !== undefined) {
                process.env.DEEPSEEK_API_KEY = previous;
            } else {
                delete process.env.DEEPSEEK_API_KEY;
            }
        }
    },
);
