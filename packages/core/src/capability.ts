/**
 * Capability 统一抽象：Tool / Function / MCP / Skill 的统一契约。
 *
 * 设计意图：
 *   - 引擎只消费 schema 视图（toSchemas）与调用结果，不关心实现形态；
 *   - definition 自带输入 / 输出 Schema 与 SLA 元数据（成本 / 延迟 / 可靠性），
 *     框架层可据此做校验、路由与子 Agent 嵌套（kind: "skill"）；
 *   - registry 是 Agent 的能力面（capabilities），白名单过滤后交给 Provider。
 */

import type { Awaitable, AgentLogger } from "./types.ts";
import type { ToolCall, ToolResult, ToolSchema } from "./tool.ts";

export type CapabilityKind = "tool" | "function" | "mcp" | "skill";

export interface CapabilityDefinition {
    name: string;
    description: string;
    /** 输入 JSON Schema。 */
    inputSchema?: Record<string, unknown>;
    /** 输出 JSON Schema。 */
    outputSchema?: Record<string, unknown>;
    kind: CapabilityKind;
    /** SLA 元数据：成本 / 延迟 / 可靠性，供路由与治理决策。 */
    metadata?: {
        cost?: number;
        latencyMs?: number;
        reliability?: number;
    };
}

export interface CapabilityInvokeContext {
    sessionId?: string;
    signal?: AbortSignal;
    log?: AgentLogger["log"];
}

/** 统一能力：声明（definition）+ 调用（invoke）。 */
export interface Capability {
    definition: CapabilityDefinition;
    invoke(
        input: Record<string, unknown>,
        ctx: CapabilityInvokeContext,
    ): Awaitable<ToolResult>;
}

export interface CapabilityRegistry {
    register(capability: Capability): void;
    registerMany(capabilities: Capability[]): void;
    unregister(name: string): boolean;
    get(name: string): Capability | undefined;
    list(): Capability[];
    /** Provider 可见的 schema 视图（白名单过滤；缺省全部）。 */
    toSchemas(whitelist?: string[]): ToolSchema[];
}
