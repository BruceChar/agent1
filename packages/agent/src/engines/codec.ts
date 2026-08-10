/**
 * 默认消息编解码器：AgentMessage ⇄ ProviderMessage 的最小实现。
 * 仅供引擎在未注入 codec 时兜底使用；厂商专属格式由上层提供 MessageCodec。
 */

import type { AgentMessage, MessagePart, MessageCodec, ProviderMessage } from "@agent-one/core";

export const defaultCodec: MessageCodec = {
    toProvider(messages: AgentMessage[]): ProviderMessage[] {
        const out: ProviderMessage[] = [];
        for (const message of messages) {
            const text = message.content
                .filter((part): part is Extract<MessagePart, { type: "text" }> => part.type === "text")
                .map((part) => part.text)
                .join("\n");
            const calls = message.content
                .filter((part): part is Extract<MessagePart, { type: "tool-call" }> => part.type === "tool-call")
                .map((part) => part.call);
            const results = message.content
                .filter((part): part is Extract<MessagePart, { type: "tool-result" }> => part.type === "tool-result")
                .map((part) => part.result);

            if (message.role === "assistant") {
                const provider: ProviderMessage = { role: "assistant", content: text };
                if (calls.length > 0) {
                    provider.toolCalls = calls;
                }
                // 思维链随 assistant 消息原样回传（DeepSeek v4 带 tools 时必须，否则 400）
                const reasoning = message.metadata?.reasoning;
                if (typeof reasoning === "string" && reasoning.length > 0) {
                    provider.reasoning = reasoning;
                }
                out.push(provider);
            } else if (message.role === "tool" && results.length > 0) {
                for (const result of results) {
                    out.push({
                        role: "tool",
                        content: typeof result.output === "string" ? result.output : JSON.stringify(result.output),
                        toolCallId: result.callId,
                    });
                }
            } else {
                out.push({ role: message.role, content: text });
            }
        }
        return out;
    },

    fromProvider(messages: ProviderMessage[]): AgentMessage[] {
        return messages.map((message, index) => {
            const parts: MessagePart[] = [];
            if (message.content) {
                parts.push({ type: "text", text: message.content });
            }
            for (const call of message.toolCalls ?? []) {
                parts.push({ type: "tool-call", call });
            }
            if (message.toolCallId) {
                parts.push({ type: "tool-result", result: { callId: message.toolCallId, output: message.content } });
            }
            const agent: AgentMessage = {
                id: `provider-${index}-${Date.now()}`,
                role: message.role,
                content: parts,
                createdAt: Date.now(),
            };
            if (message.reasoning) {
                agent.metadata = { reasoning: message.reasoning };
            }
            return agent;
        });
    },
};
