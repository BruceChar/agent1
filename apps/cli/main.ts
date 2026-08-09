/**
 * Agent One CLI
 *
 * 模式：
 *   - 一次性问答：node --experimental-strip-types apps/cli/main.ts "用 bash 列出当前目录"
 *   - 交互聊天：  node --experimental-strip-types apps/cli/main.ts
 *                 （Ctrl+C 中断当前回合；/exit 或 Ctrl+D 退出）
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
    createDeepSeekClient,
    createMemory,
    createToolRegistry,
    defaultParadigm,
    prethinkPlanExecuteParadigm,
} from "@agent-one/agent";
import type {
    AgentDependencies,
    AgentParadigm,
    AgentSpec,
    LLMClient,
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
const paradigm: AgentParadigm =
    options.paradigm === "prethink-plan-execute" ? prethinkPlanExecuteParadigm : defaultParadigm;

const spec: AgentSpec = {
    name: "cli",
    systemPrompt: "你是一个终端助手。优先用 bash 工具完成用户任务，最后用中文简洁回答。",
    tools: ["bash"],
    maxSteps: Number(options.steps),
};

const client: LLMClient = createDeepSeekClient({ maxRetries: 2 });

/** 跨回合共享的组件；signal / onDelta 每回合单独注入。 */
const baseDeps: Omit<AgentDependencies, "signal" | "onDelta"> = {
    provider: client,
    context: createContext(),
    memory: createMemory(),
    tools: createToolRegistry([bashTool]),
};

let running = false;
let currentAbort: AbortController | undefined;
let messageCursor = 0;

process.on("SIGINT", () => {
    if (running) {
        stdout.write("\n(中断当前回合)\n");
        currentAbort?.abort();
    } else {
        stdout.write("\n(退出)\n");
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
                console.log(`→ 结果: ${out}${part.result.isError ? " [error]" : ""}`);
            }
        }
    }
}

/** 执行一个回合：创建 Agent → run() → 输出工具轨迹与终止信息。 */
async function runTurn(prompt: string, onDelta?: (text: string) => void): Promise<void> {
    const controller = new AbortController();
    currentAbort = controller;
    running = true;
    let stopReason: string | undefined;
    let aborted = false;
    try {
        const deps: AgentDependencies = {
            ...baseDeps,
            ...(onDelta ? { onDelta } : {}),
            signal: controller.signal,
        };
        const agent = await createAgent(spec, deps, { input: { text: prompt }, paradigm });
        await agent.run();
        stopReason = agent.engine.state.stopReason ?? agent.engine.state.phase;
        aborted = controller.signal.aborted;
        await agent.dispose();
    } finally {
        running = false;
        currentAbort = undefined;
    }

    renderNewMessages();
    console.log(aborted ? "\n(已中断)" : `\n[${stopReason}]`);
}

async function oneShot(prompt: string): Promise<void> {
    console.log(`Engine mode: ${paradigm.name} | Provider: ${client.provider.name}`);
    console.log(`User Question: ${prompt}`);
    await runTurn(prompt, streamPrinter());
    console.log("");
}

async function interactive(): Promise<void> {
    const rl = readline.createInterface({ input: stdin, output: stdout, prompt: "user> " });
    console.log(`交互模式（范式: ${paradigm.name}）：直接输入问题；/exit 退出；Ctrl+C 中断当前回合`);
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
        await runTurn(text, streamPrinter());
        rl.prompt();
    }
    rl.close();
    console.log("再见");
}

const prompt = program.args[0];
if (prompt) {
    await oneShot(prompt);
} else {
    await interactive();
}
