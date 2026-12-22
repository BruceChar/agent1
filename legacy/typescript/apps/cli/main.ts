/**
 * Agent One CLI
 *
 * 模式：
 *   - 一次性问答：node --experimental-strip-types apps/cli/main.ts "用 bash 列出当前目录"
 *   - 交互聊天：  node --experimental-strip-types apps/cli/main.ts
 *                 （Ctrl+C 中断当前回合；Ctrl+D / /exit 退出）
 *
 * 交互式命令：
 *   /provider    打开 Provider 选择菜单（↑/↓ 移动、回车/数字选择、0/q 跳过）
 *   /engine      打开范式引擎选择菜单
 *   /paradigm <name>  快捷切换范式（react | prethink-plan-execute）
 *   /help        显示帮助
 *
 * 输入实现（TTY）：raw mode + keypress 状态机（command / menu / running 三态），
 * readline 仅用于非 TTY 管道输入；菜单字节不会被行解析器二次捕获。
 *
 * 关键设计：AgentRuntime（Harness）跨回合存活（只 createAgentRuntime 一次）。
 *   - 每轮输入经 runtime.submit() 提交：内核 step 驱动引擎一轮，上下文 / 记忆 / 能力保留；
 *   - 切换 Provider / 引擎经 runtime.updateProvider() / runtime.updateEngine()，不重建。
 *
 * 流式输出：assistant 文本逐字打印（订阅 AgentEvent 事件流）。
 */

import { mkdirSync } from "node:fs";
import { resolve } from "node:path";
import { stdin, stdout } from "node:process";
import { emitKeypressEvents } from "node:readline";
import readline from "node:readline/promises";
import type { AgentRuntime } from "@agent-one/agent";
import {
    bashTool,
    createAgentRuntime,
    createCapabilityRegistry,
    createContext,
    createMemory,
    createMessageBus,
    defaultParadigm,
    prethinkPlanExecuteParadigm,
    reactParadigm,
} from "@agent-one/agent";
import type {
    AgentDependencies,
    AgentObserver,
    AgentParadigm,
    AgentSpec,
    LLMProvider,
    Workspace,
} from "@agent-one/core";
import type { ProviderClientEvent } from "@agent-one/providers";
import { createDeepSeekClient, DEEPSEEK_V4_FLASH, DEEPSEEK_V4_PRO } from "@agent-one/providers";
import { program } from "commander";

program
    .name("agent-one")
    .description("Agent One CLI")
    .version("1.0.0")
    .argument("[prompt]", "要执行的任务（缺省进入交互模式）")
    .option("-p, --paradigm <name>", "范式：react | prethink-plan-execute", "react");

program.parse();
const options = program.opts();
const promptArg = program.args[0];
let paradigm: AgentParadigm =
    options.paradigm === "prethink-plan-execute" ? prethinkPlanExecuteParadigm : defaultParadigm;

const spec: AgentSpec = {
    name: "cli",
    systemPrompt: "you are a smart agent, you can use tools to help you complete tasks",
    tools: ["bash"],
};

/* ------------------------- Provider / 引擎注册表 ------------------------- */

interface ProviderOption {
    name: string;
    description: string;
    create(): LLMProvider;
}

/** Provider client 事件 → 控制台（监测 / 重试 / 错误可视化；正常响应静默）。 */
const providerEventLogger = (event: ProviderClientEvent): void => {
    switch (event.type) {
        case "retry":
            console.log(`→ provider retry #${event.attempt + 1} (${event.error.code}), delay ${event.delayMs}ms`);
            break;
        case "error":
            console.log(`→ provider error [${event.error.code}] ${event.error.message}`);
            break;
        default:
            break;
    }
};

/** 可选 Provider：切换 = runtime.updateProvider(厂商具体化的 client)，不重建。 */
const providerOptions: ProviderOption[] = [
    {
        name: "DeepSeek V4 Flash",
        description: "通用 / 高并发，默认模型 deepseek-v4-flash",
        create: () => createDeepSeekClient({ defaultModel: DEEPSEEK_V4_FLASH }),
        // createProviderClient({
        //     provider: createDeepSeekClient({ defaultModel: DEEPSEEK_V4_FLASH }),
        //     maxRetries: 2,
        //     onEvent: providerEventLogger,
        // }),
    },
    {
        name: "DeepSeek V4 Pro",
        description: "深度推理 / Agent 场景，默认模型 deepseek-v4-pro",
        create: () => createDeepSeekClient({ defaultModel: DEEPSEEK_V4_PRO }),
        // createProviderClient({
        //     provider: createDeepSeekClient({ defaultModel: DEEPSEEK_V4_PRO }),
        //     maxRetries: 2,
        //     onEvent: providerEventLogger,
        // }),
    },
];

interface EngineOption {
    name: string;
    description: string;
    paradigm: AgentParadigm;
}

/** 可选范式引擎：切换 = runtime.updateEngine(paradigm)，当前状态移交新引擎。 */
const engineOptions: EngineOption[] = [
    { name: "react", description: "ReAct：think → act → observe", paradigm: reactParadigm },
    {
        name: "prethink-plan-execute",
        description: "PreThink → Plan → (Act → Observe)*",
        paradigm: prethinkPlanExecuteParadigm,
    },
];

/* ------------------------- 事件渲染 ------------------------- */

/** assistant 文本流式打印机：每回合开始 reset，首个片段前加前缀。 */
const printer = {
    started: false,
    reset(): void {
        this.started = false;
    },
    print(text: string): void {
        if (!this.started) {
            stdout.write("\nassistant> ");
            this.started = true;
        }
        stdout.write(text);
    },
};

/** 事件观察者：流式文本 / 工具轨迹 / 整轮结果实时渲染，不再事后翻查上下文。 */
const cliObserver: AgentObserver = {
    onEvent(event) {
        switch (event.type) {
            case "stream":
                printer.print(event.text);
                break;
            case "tool-call":
                console.log(`→ ${event.call.name}(${JSON.stringify(event.call.arguments)})`);
                break;
            case "tool-result": {
                const out =
                    typeof event.result.output === "string" ? event.result.output : JSON.stringify(event.result.output);
                console.log(`→ Result: ${out}${event.result.isError ? " [error]" : ""}`);
                break;
            }
            case "finished": {
                const result = event.result;
                if (result.stopReason === "aborted") {
                    console.log("\n(Interrupted)");
                    break;
                }
                const s = result.stats;
                const detail = ` · ${s.stepCount} 步 · ${s.llmCalls} LLM · ${s.toolCalls} 工具 · ${
                    s.usage.totalTokens ?? 0
                } tokens · ${(s.durationMs / 1000).toFixed(1)}s`;
                console.log(
                    result.error ? `\n[error] ${result.error.message}${detail}` : `\n[${result.stopReason}]${detail}`,
                );
                break;
            }
            default:
                break;
        }
    },
};

/** per-Session 工作目录：bash 等能力只在该目录内执行（能力不自决环境，不回退宿主 cwd）。 */
function createSessionWorkspace(): Workspace {
    const c = (globalThis as { crypto?: { randomUUID?: () => string } }).crypto;
    const sessionId = c && typeof c.randomUUID === "function" ? c.randomUUID() : `s-${Date.now()}`;
    const cwd = resolve(".agent-one", "sessions", sessionId, "work");
    mkdirSync(cwd, { recursive: true });
    return { cwd, writableRoots: [cwd] };
}

/** Agent 长期持有的依赖；provider / signal 按需注入。 */
const baseDeps: Omit<AgentDependencies, "signal" | "provider"> = {
    context: createContext(),
    memory: createMemory(),
    capabilities: createCapabilityRegistry([bashTool]),
    workspace: createSessionWorkspace(),
    bus: createMessageBus(),
    observers: [cliObserver],
};

/* ------------------------- 模块状态 ------------------------- */

let runtime: AgentRuntime;
let currentProvider: LLMProvider;
let running = false;
let currentAbort: AbortController | undefined;
let closed = false;

// 非 TTY 行模式（readline）
let rl: readline.Interface | undefined;
let pendingLine: ((line: string) => void) | undefined;

// TTY keypress 模式
let inputBuffer = "";
interface MenuState {
    title: string;
    options: Array<{ name: string; description?: string }>;
    cursor: number;
    lines: number;
    resolve: (index: number | undefined) => void;
}
let menu: MenuState | undefined;

process.on("SIGINT", () => {
    // TTY raw 模式下 Ctrl+C 由 keypress 处理，不会走到这里
    if (running) {
        stdout.write("\n(Interrupted)\n");
        currentAbort?.abort();
    } else {
        stdout.write("\n(Exiting)\n");
        void cleanupAndExit();
    }
});

/* ------------------------- 交互式菜单 ------------------------- */

/** 打开选择菜单（TTY 下保持选择环境，↑/↓ + 回车 + 数字；非 TTY 退回行输入）。 */
function openMenu(title: string, options: Array<{ name: string; description?: string }>): Promise<number | undefined> {
    if (!stdin.isTTY) {
        return fallbackLineMenu(title, options);
    }
    return new Promise((resolve) => {
        menu = { title, options, cursor: 0, lines: 0, resolve };
        drawMenu(menu);
    });
}

/** 渲染菜单：已有渲染时上移光标重画，保持菜单原位。 */
function drawMenu(state: MenuState): void {
    const lines: string[] = [
        `\n${state.title}`,
        ...state.options.map((option, i) => {
            const marker = i === state.cursor ? "▸" : " ";
            const desc = option.description ? ` — ${option.description}` : "";
            return `${marker} ${i + 1}) ${option.name}${desc}`;
        }),
        `${state.cursor === state.options.length ? "▸" : " "} 0) 跳过 / 退出`,
        "（↑/↓ 移动，回车选择，输入编号直接选，q 跳过）",
    ];
    if (state.lines > 0) {
        stdout.write(`\x1b[${state.lines}A`);
    }
    for (const line of lines) {
        stdout.write(`\r\x1b[K${line}\n`);
    }
    state.lines = lines.length;
}

/** 结束菜单并回到输入态。 */
function finishMenu(index: number | undefined): void {
    if (!menu) return;
    const state = menu;
    menu = undefined;
    state.resolve(index);
}

/** 菜单按键处理（TTY raw keypress）。 */
function handleMenuKey(str: string | undefined, key: { name?: string; ctrl?: boolean }): void {
    const state = menu;
    if (!state) return;
    const count = state.options.length + 1;
    if (key.ctrl && key.name === "c") {
        stdout.write("\n");
        finishMenu(undefined);
        return;
    }
    if (key.name === "up") {
        state.cursor = (state.cursor - 1 + count) % count;
        drawMenu(state);
        return;
    }
    if (key.name === "down") {
        state.cursor = (state.cursor + 1) % count;
        drawMenu(state);
        return;
    }
    if (key.name === "escape" || str === "q" || str === "Q") {
        finishMenu(undefined);
        return;
    }
    if (key.name === "return" || key.name === "enter") {
        finishMenu(state.cursor < state.options.length ? state.cursor : undefined);
        return;
    }
    if (str && /^[0-9]$/.test(str)) {
        const n = Number(str);
        if (n === 0) {
            finishMenu(undefined);
        } else if (n >= 1 && n <= state.options.length) {
            finishMenu(n - 1);
        }
    }
}

/** 非 TTY 兜底：行输入选择（回车=第 1 项，输入编号回车，0/q 跳过）。 */
async function fallbackLineMenu(
    title: string,
    options: Array<{ name: string; description?: string }>,
): Promise<number | undefined> {
    console.log(`\n${title}`);
    options.forEach((option, i) => {
        console.log(`  ${i + 1}) ${option.name}${option.description ? ` — ${option.description}` : ""}`);
    });
    console.log(`  0) 跳过 / 退出`);
    for (;;) {
        console.log(`输入编号选择 (1-${options.length}, 回车=第 1 项, 0/q=跳过)> `);
        const line = (await readLine()).trim();
        if (line === "q" || line === "Q" || line === "cancel" || line === "0") {
            return undefined;
        }
        if (line === "") {
            return 0;
        }
        const n = Number(line);
        if (Number.isInteger(n) && n >= 1 && n <= options.length) {
            return n - 1;
        }
        console.log(`无效输入，请输入 1-${options.length}、0 跳过或 q 取消`);
    }
}

/** 非 TTY：读一行（由行事件 resolve）。 */
function readLine(): Promise<string> {
    return new Promise((resolve) => {
        pendingLine = resolve;
    });
}

/* ------------------------- 命令处理 ------------------------- */

function printHelp(): void {
    console.log(`
当前运行时配置：
  Provider：${currentProvider.name}
  Engine：${paradigm.name}

更新 Provider：
  /provider        打开选择菜单（↑/↓ 移动，回车 / 编号选择，0/q 跳过）
                    当前可选：${providerOptions.map((option) => option.name).join(" | ")}

更新引擎：
  /engine          打开选择菜单（同上）
                    当前可选：${engineOptions.map((option) => option.name).join(" | ")}
  /paradigm <name> 快捷切换范式：${engineOptions.map((option) => option.name).join(" | ")}

会话控制：
  /help            显示本帮助
  /exit            退出（或 Ctrl+D / Ctrl+C）`);
}

async function chooseProvider(): Promise<void> {
    const index = await openMenu("选择 Provider：", providerOptions);
    if (index === undefined) {
        return;
    }
    const next = providerOptions[index]!.create();
    runtime.updateProvider(next);
    currentProvider = next;
    console.log(`→ Provider 已切换：${next.name}`);
}

async function chooseEngine(): Promise<void> {
    const index = await openMenu("选择范式引擎：", engineOptions);
    if (index === undefined) {
        return;
    }
    paradigm = engineOptions[index]!.paradigm;
    runtime.updateEngine(paradigm);
    console.log(`→ Engine 已切换：${paradigm.name}`);
}

function switchParadigm(name: string): void {
    const option = engineOptions.find((item) => item.name === name);
    if (!option) {
        console.log("未知范式：react | prethink-plan-execute");
        return;
    }
    paradigm = option.paradigm;
    runtime.updateEngine(paradigm);
    console.log(`→ Engine 已切换：${paradigm.name}`);
}

/** 执行一个回合：runtime.submit()；渲染由事件观察者完成。 */
async function runTurn(prompt: string): Promise<void> {
    printer.reset();
    const controller = new AbortController();
    currentAbort = controller;
    running = true;
    try {
        await runtime.submit({ text: prompt }, { signal: controller.signal });
    } finally {
        running = false;
        currentAbort = undefined;
    }
}

/** 处理一行用户输入（命令或任务）。 */
async function handleLine(text: string): Promise<void> {
    if (!text) {
        return;
    }
    if (text === "/exit" || text === "/quit" || text === "exit" || text === "quit") {
        await cleanupAndExit();
        return;
    }
    if (text === "/help" || text === "/h") {
        printHelp();
        return;
    }
    if (text.startsWith("/provider")) {
        await chooseProvider();
        return;
    }
    if (text.startsWith("/engine")) {
        await chooseEngine();
        return;
    }
    if (text.startsWith("/paradigm")) {
        const name = text.split(/\s+/)[1];
        if (name) {
            switchParadigm(name);
        } else {
            await chooseEngine();
        }
        return;
    }
    await runTurn(text);
}

/* ------------------------- 输入循环（TTY keypress / 非 TTY 行） ------------------------- */

/** TTY：重绘输入行。 */
function renderPrompt(): void {
    if (closed || menu) return;
    stdout.write(`\r\x1b[Kuser> ${inputBuffer}`);
}

/** 提交当前输入行。 */
function submitLine(): void {
    const line = inputBuffer;
    inputBuffer = "";
    stdout.write("\n");
    if (!line.trim()) {
        renderPrompt();
        return;
    }
    void handleLine(line.trim()).then(() => {
        if (!closed) renderPrompt();
    });
}

/** TTY：统一 keypress 状态机（command / menu / running）。 */
function handleKeypress(str: string | undefined, key: { name?: string; ctrl?: boolean; meta?: boolean }): void {
    if (menu) {
        handleMenuKey(str, key);
        return;
    }
    if (running) {
        // 回合执行中：只响应 Ctrl+C 中断
        if (key.ctrl && key.name === "c") {
            stdout.write("\n(Interrupted)\n");
            currentAbort?.abort();
        }
        return;
    }
    if (key.ctrl && key.name === "c") {
        stdout.write("\n(Exiting)\n");
        void cleanupAndExit();
        return;
    }
    if (key.ctrl && key.name === "d") {
        stdout.write("\n");
        void cleanupAndExit();
        return;
    }
    if (key.name === "return" || key.name === "enter") {
        submitLine();
        return;
    }
    if (key.name === "backspace") {
        inputBuffer = inputBuffer.slice(0, -1);
        renderPrompt();
        return;
    }
    if (str && str.length === 1 && !key.ctrl && !key.meta) {
        inputBuffer += str;
        renderPrompt();
    }
}

async function cleanupAndExit(): Promise<void> {
    if (closed) return;
    closed = true;
    if (stdin.isTTY) {
        stdin.setRawMode(false);
    }
    await runtime?.dispose();
    process.exit(0);
}

/* ------------------------- 入口 ------------------------- */

(async () => {
    // wiring：协议层（DeepSeek）→ 装饰器（重试 / 日志 / 错误映射）→ 注入 Agent
    currentProvider = providerOptions[0]!.create();
    runtime = await createAgentRuntime(spec, { ...baseDeps, provider: currentProvider });

    // 一次性问答模式：main.ts "<prompt>" 执行一个回合后退出
    if (promptArg) {
        await runTurn(promptArg);
        await runtime.dispose();
        return;
    }

    console.log(`Engine mode: ${paradigm.name} | Provider: ${currentProvider.name}`);
    console.log(`Workspace: ${baseDeps.workspace?.cwd ?? "(none)"}（bash 等能力只在此目录内执行）`);
    console.log("输入 /exit 或 Ctrl+D 退出；Ctrl+C 中断当前回合；/help 查看命令");

    // 非 TTY（管道输入）：readline 行模式
    if (!stdin.isTTY) {
        rl = readline.createInterface({ input: stdin, output: stdout });
        let lineQueue: Promise<void> = Promise.resolve();
        rl.on("line", (line) => {
            if (pendingLine) {
                const resolve = pendingLine;
                pendingLine = undefined;
                resolve(line);
                return;
            }
            // 串行处理：一行（含一个回合）完成后再处理下一行
            lineQueue = lineQueue.then(() => handleLine(line.trim()));
        });
        rl.on("close", () => {
            // 等排队的回合处理完再退出（EOF 不打断进行中的回合）
            void lineQueue.then(() => cleanupAndExit());
        });
        return;
    }

    // TTY：raw keypress 状态机
    emitKeypressEvents(stdin);
    stdin.setRawMode(true);
    stdin.on("keypress", handleKeypress);
    renderPrompt();
})().catch((err) => {
    console.error("Fatal error:", err);
    process.exit(1);
});
