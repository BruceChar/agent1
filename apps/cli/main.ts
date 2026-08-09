/**
 * Agent One CLI：ReAct 范式端到端 demo。
 *
 * 用法：
 *   node --experimental-strip-types apps/cli/main.ts "用 bash 列出当前目录下的文件"
 *
 * 结果通过 agent.context.messages（完整轨迹）与 agent.engine.state 读取，
 * run() 只负责启动执行。
 */

import { program } from "commander";
import { deepseekProvider } from "@agent-one/provider-deepseek";
import {
    bashTool,
    createAgent,
    createContext,
    createMemory,
    createToolRegistry,
    defaultParadigm,
    prethinkPlanExecuteParadigm,
} from "@agent-one/agent";
import type { Agent, AgentMessage, AgentParadigm, AgentSpec } from "@agent-one/core";

program
    .name("agent-one")
    .description("Agent One CLI")
    .version("1.0.0")
    .argument("[prompt]", "要执行的任务", "用 bash 列出当前目录下的文件")
    .option("-p, --paradigm <name>", "范式：react | prethink-plan-execute", "react")
    .option("-s, --steps <n>", "最大执行步数", "10");

program.parse();
const options = program.opts();
const prompt = program.args[0] ?? "用 bash 列出当前目录下的文件";
const paradigm: AgentParadigm =
    options.paradigm === "prethink-plan-execute" ? prethinkPlanExecuteParadigm : defaultParadigm;

const spec: AgentSpec = {
    name: "cli-demo",
    systemPrompt: "你是一个终端助手。优先用 bash 工具完成用户任务，最后用中文简洁回答。",
    tools: ["bash"],
    maxSteps: Number(options.steps),
};

const agent: Agent = await createAgent(
    spec,
    {
        provider: deepseekProvider,
        context: createContext(),
        memory: createMemory(),
        tools: createToolRegistry([bashTool]),
    },
    { input: { text: prompt }, paradigm },
);

console.log(`\nAgent: ${agent.id} | 范式: ${paradigm.name} | Provider: ${deepseekProvider.name}`);
console.log(`任务: ${prompt}\n`);

await agent.run();

for (const message of agent.context.messages) {
    renderMessage(message);
}

console.log("\n=== 最终答案 ===");
console.log(lastAssistantText(agent) ?? "(无)");
console.log(`\nstop: ${agent.engine.state.stopReason ?? agent.engine.state.phase} | 步数: ${agent.engine.state.stepCount}`);
await agent.dispose();

function renderMessage(message: AgentMessage): void {
    for (const part of message.content) {
        if (part.type === "text" && part.text) {
            console.log(`\n${message.role}: ${part.text}`);
        } else if (part.type === "tool-call") {
            console.log(`\n→ ${part.call.name}(${JSON.stringify(part.call.arguments)})`);
        } else if (part.type === "tool-result") {
            const out = typeof part.result.output === "string" ? part.result.output : JSON.stringify(part.result.output);
            console.log(`→ 结果: ${out}${part.result.isError ? " [error]" : ""}`);
        }
    }
}

function lastAssistantText(agent: Agent): string | undefined {
    for (const message of [...agent.context.messages].reverse()) {
        if (message.role !== "assistant") continue;
        for (const part of message.content) {
            if (part.type === "text" && part.text) return part.text;
        }
    }
    return undefined;
}
