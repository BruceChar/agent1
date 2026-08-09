/**
 * 工具实现：bash / shell 命令工具 + 内存 ToolRegistry。
 *
 * bash 工具的边界：接收 { command: string }，在子进程执行并返回
 * stdout/stderr；非零退出码包装为 isError 的 ToolResult。
 */

import { exec } from "node:child_process";
import { promisify } from "node:util";
import type {
    AgentTool,
    ToolRegistry,
    ToolResult,
    ToolSchema,
} from "@agent-one/core";

const execAsync = promisify(exec);

export interface BashToolOptions {
    /** 工作目录；缺省继承进程 cwd。 */
    cwd?: string;
    /** 命令超时（ms）；缺省 30s。 */
    timeoutMs?: number;
}

export function createBashTool(options?: BashToolOptions): AgentTool {
    return {
        name: "bash",
        description: "执行一条 shell 命令并返回 stdout/stderr。参数：{ command: string }",
        parameters: {
            type: "object",
            properties: {
                command: { type: "string", description: "要执行的 shell 命令" },
            },
            required: ["command"],
        },
        async execute(args, ctx): Promise<ToolResult> {
            const command = typeof args.command === "string" ? args.command.trim() : "";
            ctx.log?.("info", `bash: ${command}`);
            if (!command) {
                return { callId: "", output: "missing command", isError: true };
            }
            try {
                const execOptions: {
                    cwd: string;
                    timeout: number;
                    maxBuffer: number;
                    signal?: AbortSignal;
                } = {
                    cwd: options?.cwd ?? process.cwd(),
                    timeout: options?.timeoutMs ?? 30_000,
                    maxBuffer: 4 * 1024 * 1024,
                };
                if (ctx.signal) {
                    execOptions.signal = ctx.signal;
                }
                const { stdout, stderr } = await execAsync(command, execOptions);
                const output = [stdout, stderr].filter(Boolean).join("\n");
                return { callId: "", output: output || "(no output)", isError: false };
            } catch (error) {
                const detail = error as { stdout?: string; stderr?: string; message?: string };
                const output = [detail.stdout, detail.stderr, detail.message]
                    .filter((part): part is string => typeof part === "string" && part.length > 0)
                    .join("\n");
                return { callId: "", output: output || String(error), isError: true };
            }
        },
    };
}

export function createToolRegistry(tools: AgentTool[] = []): ToolRegistry {
    const map = new Map<string, AgentTool>();
    for (const tool of tools) {
        map.set(tool.name, tool);
    }
    return {
        register(tool) {
            map.set(tool.name, tool);
        },
        registerMany(items) {
            for (const tool of items) map.set(tool.name, tool);
        },
        unregister(name) {
            return map.delete(name);
        },
        get(name) {
            return map.get(name);
        },
        list() {
            return [...map.values()];
        },
        toSchemas(whitelist) {
            const schemas: ToolSchema[] = [];
            for (const tool of map.values()) {
                if (whitelist && !whitelist.includes(tool.name)) continue;
                const schema: ToolSchema = { name: tool.name, description: tool.description };
                if (tool.parameters) {
                    schema.parameters = tool.parameters;
                }
                schemas.push(schema);
            }
            return schemas;
        },
    };
}

export const bashTool: AgentTool = createBashTool();

/** 默认工具集：bash。 */
export const defaultTools: AgentTool[] = [bashTool];
