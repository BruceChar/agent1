/**
 * Agent One CLI
 *
 * 模式：
 *   - 一次性问答：node --experimental-strip-types apps/cli/main.ts "用 bash 列出当前目录"
 *   - 交互聊天：  node --experimental-strip-types apps/cli/main.ts
 *                 （Ctrl+C 中断当前回合；/exit 或 Ctrl+D 退出；/paradigm 切换范式）
 *
 * 关键设计：Agent 实例跨回合存活（只 createAgent 一次）。
 *   - 每轮输入经 agent.submit() 提交：引擎重置到初始状态，上下文 / 记忆 / 工具保留；
 *   - 切换范式经 agent.updateEngine()，切换模型接入经 agent.updateProvider()，
 *     不重建 Agent；Agent 只认 LLMProvider 接口。
 *
 * 流式输出：assistant 文本逐字打印（引擎经 onDelta 回调）。
 */

import { program } from "commander";
import readline from "node:readline/promises";
import { stdin, stdout } from "node:process";
import {
    bashTool,
    createAgent,
    createContext,
    createMemory,
    createDeepSeekProvider,
    createToolRegistry,
    defaultParadigm,
    prethinkPlanExecuteParadigm,
    reactParadigm,
} from "@agent-one/agent";
import { createProviderProxy } from "@agent-one/core";
import type {
    Agent,
    AgentDependencies,
    AgentParadigm,
    AgentRunResult,
    AgentSpec,
    LLMProvider,
} from "@agent-one/core";

program
    .name("agent-one")
    .description("Agent One CLI")
    .version("1.0.0")
    .argument("[prompt]", "要执行的任务（缺省进入交互模式）")
    .option("-p, --paradigm <name>", "范式：react | prethink-plan-execute", "react")
    .option("-s, --steps <n>", "最大执行步数", "10");

program.parse();
const options = program.opts();
const promptArg = program.args[0];
let paradigm: AgentParadigm =
    options.paradigm === "prethink-plan-execute" ? prethinkPlanExecuteParadigm : defaultParadigm;

const spec: AgentSpec = {
    name: "cli",
    systemPrompt: "你是一个终端助手。优先用 bash 工具完成用户任务，最后用中文简洁回答。",
    tools: ["bash"],
    maxSteps: Number(options.steps),
};

/** wiring：协议层（DeepSeek）→ 装饰器（重试 / 日志 / 错误映射）→ 注入 Agent。 */
const provider: LLMProvider = createProviderProxy({
    provider: createDeepSeekProvider(),
    maxRetries: 2,
});

/** Agent 长期持有的依赖；signal / onDelta 每回合经 submit() 单独注入。 */
const baseDeps: Omit<AgentDependencies, "signal" | "onDelta" | "onStep"> = {
    provider,
    context: createContext(),
    memory: createMemory(),
    tools: createToolRegistry([bashTool]),
};

let running = false;
let currentAbort: AbortController | undefined;
let messageCursor = 0;

process.on("SIGINT", () => {
    if (running) {
        stdout.write("\n(Interrupted)\n");
        currentAbort?.abort();
    } else {
        stdout.write("\n(Exiting)\n");
        process.exit(0);
    }
});

/** 逐字打印 assistant 文本；首个片段前加前缀。 */
function streamPrinter(): (text: string) => void {
    let started = false;
    return (text) => {
        if (!started) {
            stdout.write("\nassistant> ");
            started = true;
        }
        stdout.write(text);
    };
}

/** 渲染本回合新增的工具调用与结果（文本已流式输出，跳过）。 */
function renderNewMessages(): void {
    const all = baseDeps.context.messages;
    const fresh = all.slice(messageCursor);
    messageCursor = all.length;
    for (const message of fresh) {
        for (const part of message.content) {
            if (part.type === "text") continue;
            if (part.type === "tool-call") {
                console.log(`→ ${part.call.name}(${JSON.stringify(part.call.arguments)})`);
            } else if (part.type === "tool-result") {
                const out = typeof part.result.output === "string" ? part.result.output : JSON.stringify(part.result.output);
                console.log(`→ Result: ${out}${part.result.isError ? " [error]" : ""}`);
            }
        }
    }
}

/** 执行一个回合：agent.submit() → 输出工具轨迹与终止信息。Agent 实例本身跨回合复用。 */
async function runTurn(agent: Agent, prompt: string, onDelta?: (text: string) => void): Promise<void> {
    const controller = new AbortController();
    currentAbort = controller;
    running = true;
    let result: AgentRunResult | undefined;
    try {
        result = await agent.submit(
            { text: prompt },
            {
                signal: controller.signal,
                ...(onDelta ? { onDelta } : {}),
            },
        );
    } finally {
        running = false;
        currentAbort = undefined;
    }

    renderNewMessages();
    console.log(
        result?.stopReason === "aborted"
            ? "\n(Interrupted)"
            : result?.error
              ? `\n[error] ${result.error.message}`
              : `\n[${result?.stopReason ?? "complete"}]`,
    );
}

/** 切换范式：不重建 Agent，只换引擎（当前状态移交新引擎）。 */
function switchParadigm(agent: Agent, name: string): void {
    if (name === "react") {
        paradigm = reactParadigm;
    } else if (name === "prethink-plan-execute") {
        paradigm = prethinkPlanExecuteParadigm;
    } else {
        console.log("unknown paradigm: react | prethink-plan-execute");
        return;
    }
    agent.updateEngine(paradigm);
    console.log(`Engine mode: ${paradigm.name}`);
}

(async () => {
    // Agent 跨回合存活：上下文 / 记忆 / 工具 / 引擎状态都保留在实例内
    const agent = await createAgent(spec, baseDeps);

    // 一次性问答模式：main.ts "<prompt>" 执行一个回合后退出
    if (promptArg) {
        await runTurn(agent, promptArg, streamPrinter());
        await agent.dispose();
        return;
    }

    // TODO: read user config for interface prompt and session bias.
    const rl = readline.createInterface({ input: stdin, output: stdout, prompt: "user> " });
    console.log(`Engine mode: ${paradigm.name} | Provider: ${provider.name}`);
    console.log("input /exit or Ctrl+D to exit, Ctrl+C to interrupt current turn, /paradigm <name> to switch");
    rl.prompt();
    for await (const line of rl) {
        const text = line.trim();
        if (!text) {
            rl.prompt();
            continue;
        }
        if (text === "/exit" || text === "/quit" || text === "exit" || text === "quit") {
            break;
        }
        if (text.startsWith("/paradigm")) {
            switchParadigm(agent, text.split(/\s+/)[1] ?? "");
            rl.prompt();
            continue;
        }
        await runTurn(agent, text, streamPrinter());
        rl.prompt();
    }
    rl.close();
    await agent.dispose();
})().catch((err) => {
    console.error("Fatal error:", err);
    process.exit(1);
});
