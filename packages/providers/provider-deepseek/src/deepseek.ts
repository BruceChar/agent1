/**
 * DeepSeek Provider：基于 OpenAI SDK 的统一 LLMClient 实现。
 * 实现 core 的 Provider 契约：ask / askSimple / askStream。
 */

import OpenAI from "openai";
import type {
    Provider,
    ProviderMessage,
    ProviderModel,
    ProviderRequest,
    ProviderResponse,
    ProviderSimpleOptions,
    ToolCall,
    ToolSchema,
} from "@agent-one/core";

const API_BASE_URL = "https://api.deepseek.com/v1";
const DEFAULT_MODEL = "deepseek-chat";
const MAX_OUTPUT_TOKENS = 8192;

function requireApiKey(): string {
    const apiKey = process.env.DEEPSEEK_API_KEY;
    if (!apiKey) {
        throw new Error("DEEPSEEK_API_KEY environment variable is not set");
    }
    return apiKey;
}

function createClient(): OpenAI {
    return new OpenAI({
        baseURL: API_BASE_URL,
        apiKey: requireApiKey(),
    });
}

function toOpenAIToolCall(call: ToolCall): OpenAI.ChatCompletionMessageToolCall {
    return {
        id: call.id,
        type: "function",
        function: { name: call.name, arguments: JSON.stringify(call.arguments ?? {}) },
    };
}

function toToolCall(call: OpenAI.ChatCompletionMessageToolCall): ToolCall {
    if (call.type !== "function") {
        // custom tool call：DeepSeek 目前不产生，兜底映射
        return { id: call.id, name: call.custom.name, arguments: { input: call.custom.input } };
    }
    let args: Record<string, unknown> = {};
    try {
        const parsed: unknown = JSON.parse(call.function.arguments);
        if (parsed && typeof parsed === "object") {
            args = parsed as Record<string, unknown>;
        }
    } catch {
        args = {};
    }
    return { id: call.id, name: call.function.name, arguments: args };
}

function toOpenAITool(tool: ToolSchema): OpenAI.ChatCompletionTool {
    return {
        type: "function",
        function: {
            name: tool.name,
            description: tool.description,
            ...(tool.parameters ? { parameters: tool.parameters } : {}),
        },
    };
}

function toOpenAIMessages(messages: ProviderMessage[]): OpenAI.ChatCompletionMessageParam[] {
    return messages.map((message) => {
        switch (message.role) {
            case "system":
                return { role: "system", content: message.content };
            case "user":
                return { role: "user", content: message.content };
            case "assistant": {
                const assistant: OpenAI.ChatCompletionAssistantMessageParam = {
                    role: "assistant",
                    content: message.content || null,
                };
                if (message.toolCalls?.length) {
                    assistant.tool_calls = message.toolCalls.map(toOpenAIToolCall);
                }
                return assistant;
            }
            case "tool": {
                if (!message.toolCallId) {
                    throw new Error("Tool messages require toolCallId");
                }
                return { role: "tool", content: message.content, tool_call_id: message.toolCallId };
            }
        }
    });
}

function toFinishReason(reason: string | null | undefined): ProviderResponse["finishReason"] {
    switch (reason) {
        case "tool_calls":
            return "tool_calls";
        case "length":
            return "length";
        case "content_filter":
            return "content_filter";
        default:
            return "stop";
    }
}

function toProviderResponse(completion: OpenAI.ChatCompletion): ProviderResponse {
    const choice = completion.choices[0];
    const response: ProviderResponse = {
        content: choice?.message.content ?? "",
        finishReason: toFinishReason(choice?.finish_reason),
    };
    if (choice?.message.tool_calls?.length) {
        response.toolCalls = choice.message.tool_calls.map(toToolCall);
    }
    const reasoning = (choice?.message as unknown as { reasoning_content?: string | null } | undefined)?.reasoning_content;
    if (reasoning) {
        response.reasoning = reasoning;
    }
    if (completion.usage) {
        response.usage = {
            ...(completion.usage.prompt_tokens != null ? { promptTokens: completion.usage.prompt_tokens } : {}),
            ...(completion.usage.completion_tokens != null ? { completionTokens: completion.usage.completion_tokens } : {}),
            ...(completion.usage.total_tokens != null ? { totalTokens: completion.usage.total_tokens } : {}),
        };
    }
    return response;
}

function errorResponse(code: string, message: string): ProviderResponse {
    return { content: "", finishReason: "error", error: { code, message } };
}

const deepseekModels: ProviderModel[] = [
    {
        id: "deepseek-chat",
        name: "DeepSeek Chat",
        capabilities: {
            supportsToolCalls: true,
            supportsStreaming: true,
            maxTokens: MAX_OUTPUT_TOKENS,
            supportedInputTypes: ["text"],
        },
    },
    {
        id: "deepseek-reasoner",
        name: "DeepSeek Reasoner",
        capabilities: {
            supportsToolCalls: false,
            supportsStreaming: true,
            maxTokens: MAX_OUTPUT_TOKENS,
            supportedInputTypes: ["text"],
        },
    },
];

function resolveModel(request: ProviderRequest): string {
    return request.model ?? DEFAULT_MODEL;
}

function findModel(model: string): ProviderModel | undefined {
    return deepseekModels.find((candidate) => candidate.id === model);
}

async function ask(request: ProviderRequest): Promise<ProviderResponse> {
    const model = resolveModel(request);
    const modelInfo = findModel(model);
    if (!modelInfo) {
        return errorResponse("model_not_found", `Unknown DeepSeek model: ${model}`);
    }
    if (request.tools?.length && !modelInfo.capabilities.supportsToolCalls) {
        return errorResponse("unsupported_request", `Model ${model} does not support tool calls`);
    }

    let client: OpenAI;
    try {
        client = createClient();
    } catch (error) {
        return errorResponse("missing_api_key", error instanceof Error ? error.message : String(error));
    }

    try {
        const completion = await client.chat.completions.create({
            model,
            messages: toOpenAIMessages(request.messages),
            stream: false,
            ...(request.tools?.length ? { tools: request.tools.map(toOpenAITool) } : {}),
            ...(request.temperature !== undefined ? { temperature: request.temperature } : {}),
            ...(request.maxTokens !== undefined ? { max_tokens: request.maxTokens } : {}),
        });
        return toProviderResponse(completion);
    } catch (error) {
        return errorResponse("request_failed", error instanceof Error ? error.message : String(error));
    }
}

async function askSimple(input: string, options?: ProviderSimpleOptions): Promise<string> {
    const messages: ProviderMessage[] = [];
    if (options?.system) {
        messages.push({ role: "system", content: options.system });
    }
    messages.push({ role: "user", content: input });

    const request: ProviderRequest = { messages };
    if (options?.temperature !== undefined) request.temperature = options.temperature;
    if (options?.maxTokens !== undefined) request.maxTokens = options.maxTokens;

    const response = await ask(request);
    if (response.error) {
        throw new Error(`[${response.error.code}] ${response.error.message}`);
    }
    return response.content;
}

async function* askStream(request: ProviderRequest): AsyncIterable<ProviderResponse> {
    const model = resolveModel(request);
    const modelInfo = findModel(model);
    if (!modelInfo) {
        yield errorResponse("model_not_found", `Unknown DeepSeek model: ${model}`);
        return;
    }

    let client: OpenAI;
    try {
        client = createClient();
    } catch (error) {
        yield errorResponse("missing_api_key", error instanceof Error ? error.message : String(error));
        return;
    }

    try {
        const stream = await client.chat.completions.create({
            model,
            messages: toOpenAIMessages(request.messages),
            stream: true,
            ...(request.tools?.length ? { tools: request.tools.map(toOpenAITool) } : {}),
            ...(request.temperature !== undefined ? { temperature: request.temperature } : {}),
            ...(request.maxTokens !== undefined ? { max_tokens: request.maxTokens } : {}),
        });
        for await (const chunk of stream) {
            const choice = chunk.choices[0];
            const delta = choice?.delta?.content;
            if (delta) {
                yield { content: delta, finishReason: toFinishReason(choice?.finish_reason) };
            }
        }
    } catch (error) {
        yield errorResponse("request_failed", error instanceof Error ? error.message : String(error));
    }
}

export const deepseekProvider: Provider = {
    id: "deepseek",
    name: "DeepSeek",
    defaultModel: DEFAULT_MODEL,
    models: deepseekModels,
    ask,
    askSimple,
    askStream,
};
