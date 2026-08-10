/**
 * 能力实现：bash / shell 命令 Capability + 内存 CapabilityRegistry。
 *
 * bash 的边界：接收 { command: string }，子进程执行并返回 stdout/stderr；
 * 非零退出码包装为 isError 的 ToolResult。审批由运行时 approveTool 钩子拦截。
 */

import { exec } from "node:child_process";
import { promisify } from "node:util";
import type {
    Capability,
    CapabilityRegistry,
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

export function createBashTool(options?: BashToolOptions): Capability {
    return {
        definition: {
            name: "bash",
            description: "执行一条 shell 命令并返回 stdout/stderr。参数：{ command: string }",
            inputSchema: {
                type: "object",
                properties: {
                    command: { type: "string", description: "要执行的 shell 命令" },
                },
                required: ["command"],
            },
            kind: "tool",
            metadata: { latencyMs: options?.timeoutMs ?? 30_000 },
        },
        async invoke(args, ctx): Promise<ToolResult> {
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

export function createCapabilityRegistry(capabilities: Capability[] = []): CapabilityRegistry {
    const map = new Map<string, Capability>();
    for (const capability of capabilities) {
        map.set(capability.definition.name, capability);
    }
    return {
        register(capability) {
            map.set(capability.definition.name, capability);
        },
        registerMany(items) {
            for (const item of items) map.set(item.definition.name, item);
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
            for (const capability of map.values()) {
                if (whitelist && !whitelist.includes(capability.definition.name)) continue;
                const schema: ToolSchema = {
                    name: capability.definition.name,
                    description: capability.definition.description,
                };
                if (capability.definition.inputSchema) {
                    schema.parameters = capability.definition.inputSchema;
                }
                schemas.push(schema);
            }
            return schemas;
        },
    };
}

export const bashTool: Capability = createBashTool();

/** 默认能力集：bash。 */
export const defaultCapabilities: Capability[] = [bashTool];
