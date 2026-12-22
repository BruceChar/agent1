/**
 * Capability 统一契约：Tool / MCP / HTTP / Skill 共用同一形状。
 *
 * 设计决策（统一接口 + 插件模式，拒绝"统一执行"）：
 *   - 统一的是"调用边界"，不是"执行方式"：bash 本质是 spawn、MCP 走协议、
 *     HTTP 走 fetch，这些差异留在各自 invoke 内部（适配器），引擎路径只有一条；
 *   - kind 只是元数据（供 UI / 路由 / 治理展示），引擎与注册表永不 switch 它；
 *   - inputSchema 一物两用：既生成模型可见的 ToolSchema（toSchemas），
 *     又在执行前做输入校验（Registry.invoke 内强制）；
 *   - Registry.invoke 是唯一受保护执行入口：白名单 → schema 校验 → 审批 →
 *     超时 → capability.invoke，任何能力实现无法绕过横切面；
 *   - skill = 一个 invoke 内部驱动子 AgentEngine 的 Capability（同一契约递归），
 *     调用方无感，嵌套能力零新增代码；
 *   - 能力不自决环境：cwd / 可写根 / signal / traceId 由运行时解析后注入
 *     InvokeContext，能力缺失环境时拒绝（如 bash 无 workspace 时不回退宿主 cwd）。
 */

import type { Awaitable, AgentLogger } from "./types.ts";
import type { ToolSchema } from "./tool.ts";

export type CapabilityKind = "tool" | "mcp" | "http" | "skill";

/** Session 文件作用域：运行时解析后注入，能力不自决。 */
export interface Workspace {
    /** 能力默认执行目录（虚拟路径解析后的物理路径）。 */
    cwd: string;
    /** 可写根目录集合；越界写入由运行时拦截（1.0 以规则校验为基线）。 */
    writableRoots: string[];
}

/** 单次调用的环境：全部由运行时注入，能力实现只读。 */
export interface InvokeContext {
    sessionId?: string;
    signal?: AbortSignal;
    log?: AgentLogger["log"];
    /** 关联追踪 ID（贯穿 Message → Provider → Invocation；1.0 预留）。 */
    traceId?: string;
    /** 解析后的文件作用域；缺失时能力应拒绝而非自行猜测。 */
    workspace?: Workspace;
    /** 执行期白名单（spec.tools）；在单入口强制校验。 */
    allowedTools?: string[];
    /** 审批钩子：拒绝（false）的调用返回 isError 结果，能力本体不执行。 */
    approve?: (name: string, input: unknown) => Awaitable<boolean>;
    /** 单次调用超时（ms）；由单入口统一实施。 */
    timeoutMs?: number;
}

/** 统一调用结果：能力只产出数据，callId 等消息面字段由引擎层包装。 */
export interface InvokeResult {
    output: unknown;
    isError?: boolean;
    durationMs?: number;
}

/** 统一能力：声明（schema）+ 执行（invoke）。 */
export interface Capability {
    name: string;
    description: string;
    /** 输入 JSON Schema：一物两用（模型工具声明 + 执行前校验）。 */
    inputSchema?: Record<string, unknown>;
    /** 输出 JSON Schema：描述能力产出（模型面由 adapter 序列化）。 */
    outputSchema?: Record<string, unknown>;
    /** 仅元数据：tool / mcp / http / skill。引擎不 switch 它。 */
    kind: CapabilityKind;
    /** SLA 元数据：成本 / 延迟 / 可靠性，供路由与治理决策。 */
    metadata?: {
        cost?: number;
        latencyMs?: number;
        reliability?: number;
    };
    invoke(input: unknown, ctx: InvokeContext): Awaitable<InvokeResult>;
}

/**
 * 能力注册表：注册 + 模型可见视图 + 唯一受保护执行入口。
 * invoke 内部固定顺序：白名单 → schema 校验 → 审批 → 超时 → capability.invoke；
 * 任何横切面（校验 / 审批 / 超时）只能在这里实施，能力实现无法绕过。
 */
export interface CapabilityRegistry {
    register(capability: Capability): void;
    registerMany(capabilities: Capability[]): void;
    unregister(name: string): boolean;
    get(name: string): Capability | undefined;
    list(): Capability[];
    /** Provider 可见的 schema 视图（白名单过滤；缺省全部）。 */
    toSchemas(whitelist?: string[]): ToolSchema[];
    /** 执行一个能力调用（单入口，带全部横切面）。 */
    invoke(name: string, input: unknown, ctx?: InvokeContext): Awaitable<InvokeResult>;
}
