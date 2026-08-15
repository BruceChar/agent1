/**
 * 能力实现：bash / shell 命令 Capability + 内存 CapabilityRegistry（单入口）。
 *
 * bash 的边界：接收 { command: string }，在 ctx.workspace.cwd 下执行并返回输出；
 * 非零退出码包装为 isError 结果。
 *   无 workspace 时拒绝执行（能力不自决环境：绝不回退宿主进程 cwd）。
 *
 * Registry.invoke 是唯一受保护执行入口，固定顺序：
 *   白名单 → schema 校验 → 审批 → 超时 → capability.invoke。
 * 白名单 / 校验 / 审批 / 超时全部在此实施，能力实现无法绕过。
 */

import { exec } from "node:child_process";
import { promisify } from "node:util";
import type {
    Awaitable,
    Capability,
    CapabilityRegistry,
    InvokeResult,
    ToolSchema,
} from "@agent-one/core";

const execAsync = promisify(exec);

/* ------------------------- 输入读取 ------------------------- */

function readCommand(input: unknown): string {
    if (typeof input !== "object" || input === null) return "";
    const command = (input as Record<string, unknown>).command;
    return typeof command === "string" ? command.trim() : "";
}

/* ------------------------- bash Capability ------------------------- */

export interface BashToolOptions {
    /** 命令超时（ms）；缺省 30s。 */
    timeoutMs?: number;
}

export function createBashTool(options?: BashToolOptions): Capability {
    return {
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
        async invoke(input, ctx): Promise<InvokeResult> {
            const command = readCommand(input);
            ctx.log?.("info", `bash: ${command}`);
            const cwd = ctx.workspace?.cwd;
            if (!cwd) {
                return {
                    output: "bash requires a workspace cwd; refusing to run in host process cwd",
                    isError: true,
                };
            }
            if (!command) {
                return { output: "missing command", isError: true };
            }
            try {
                const execOptions: {
                    cwd: string;
                    timeout: number;
                    maxBuffer: number;
                    signal?: AbortSignal;
                } = {
                    cwd,
                    timeout: options?.timeoutMs ?? 30_000,
                    maxBuffer: 4 * 1024 * 1024,
                };
                if (ctx.signal) {
                    execOptions.signal = ctx.signal;
                }
                const { stdout, stderr } = await execAsync(command, execOptions);
                const output = [stdout, stderr].filter(Boolean).join("\n");
                return { output: output || "(no output)", isError: false };
            } catch (error) {
                const detail = error as { stdout?: string; stderr?: string; message?: string };
                const output = [detail.stdout, detail.stderr, detail.message]
                    .filter((part): part is string => typeof part === "string" && part.length > 0)
                    .join("\n");
                return { output: output || String(error), isError: true };
            }
        },
    };
}

/* ------------------------- 迷你 JSON Schema 校验（单入口用） ------------------------- */

/**
 * 校验输入是否符合 JSON Schema 子集（object / string / number / integer / boolean /
 * array + properties / required / items）。能力声明只使用该子集；未声明的关键字不校验。
 */
function validateInput(schema: Record<string, unknown>, input: unknown): string | undefined {
    switch (schema.type) {
        case "object": {
            if (typeof input !== "object" || input === null || Array.isArray(input)) {
                return "expected object";
            }
            const obj = input as Record<string, unknown>;
            const required = Array.isArray(schema.required) ? schema.required : [];
            for (const key of required) {
                if (typeof key === "string" && !(key in obj)) {
                    return `missing required property: ${key}`;
                }
            }
            const properties = schema.properties as Record<string, Record<string, unknown>> | undefined;
            if (properties) {
                for (const [key, propSchema] of Object.entries(properties)) {
                    if (!(key in obj)) continue;
                    const problem = validateInput(propSchema, obj[key]);
                    if (problem) return `${key}: ${problem}`;
                }
            }
            return undefined;
        }
        case "string":
            return typeof input === "string" ? undefined : "expected string";
        case "number":
            return typeof input === "number" ? undefined : "expected number";
        case "integer":
            return typeof input === "number" && Number.isInteger(input) ? undefined : "expected integer";
        case "boolean":
            return typeof input === "boolean" ? undefined : "expected boolean";
        case "array": {
            if (!Array.isArray(input)) return "expected array";
            const items = schema.items as Record<string, unknown> | undefined;
            if (items) {
                for (const item of input) {
                    const problem = validateInput(items, item);
                    if (problem) return `item: ${problem}`;
                }
            }
            return undefined;
        }
        default:
            return undefined; // 未声明的 schema 不校验
    }
}

/* ------------------------- 超时包装（单入口用） ------------------------- */

/** 超时包装：超时返回 isError 结果；底层调用继续但结果被丢弃（1.0 简化）。 */
function withToolTimeout(ms: number, run: () => Awaitable<InvokeResult>): Promise<InvokeResult> {
    return new Promise((resolve) => {
        const timer = setTimeout(() => {
            resolve({ output: `capability timed out after ${ms}ms`, isError: true, durationMs: ms });
        }, ms);
        Promise.resolve(run()).then(
            (result) => {
                clearTimeout(timer);
                resolve(result);
            },
            (error: unknown) => {
                clearTimeout(timer);
                resolve({
                    output: error instanceof Error ? error.message : String(error),
                    isError: true,
                });
            },
        );
    });
}

/* ------------------------- Registry（单入口） ------------------------- */

export function createCapabilityRegistry(capabilities: Capability[] = []): CapabilityRegistry {
    const map = new Map<string, Capability>();
    for (const capability of capabilities) {
        map.set(capability.name, capability);
    }
    return {
        register(capability) {
            map.set(capability.name, capability);
        },
        registerMany(items) {
            for (const capability of items) map.set(capability.name, capability);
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
                if (whitelist && !whitelist.includes(capability.name)) continue;
                const schema: ToolSchema = {
                    name: capability.name,
                    description: capability.description,
                };
                if (capability.inputSchema) {
                    schema.parameters = capability.inputSchema;
                }
                schemas.push(schema);
            }
            return schemas;
        },
        async invoke(name, input, ctx = {}) {
            const startedAt = Date.now();
            const fail = (message: string): InvokeResult => ({
                output: message,
                isError: true,
                durationMs: Date.now() - startedAt,
            });

            const capability = map.get(name);
            if (!capability) {
                return fail(`unknown capability: ${name}`);
            }
            // 白名单（执行期二次校验，视图层过滤不构成安全边界）
            if (ctx.allowedTools && !ctx.allowedTools.includes(name)) {
                return fail(`capability not allowed: ${name}`);
            }
            // schema 校验（模型输出不可信，入界前校验）
            if (capability.inputSchema) {
                const problem = validateInput(capability.inputSchema, input);
                if (problem) {
                    return fail(`invalid input for ${name}: ${problem}`);
                }
            }
            // 审批钩子
            if (ctx.approve) {
                let approved = false;
                try {
                    approved = await ctx.approve(name, input);
                } catch {
                    approved = false;
                }
                if (!approved) {
                    return fail(`capability call rejected: ${name}`);
                }
            }
            // 超时（可选）
            const run = () => capability.invoke(input, ctx);
            const result =
                ctx.timeoutMs !== undefined ? await withToolTimeout(ctx.timeoutMs, run) : await run();
            return {
                output: result.output,
                ...(result.isError !== undefined ? { isError: result.isError } : {}),
                ...(result.durationMs !== undefined ? { durationMs: result.durationMs } : {}),
            };
        },
    };
}

export const bashTool: Capability = createBashTool();

/** 默认能力集：bash。 */
export const defaultCapabilities: Capability[] = [bashTool];
