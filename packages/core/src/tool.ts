/**
 * 工具抽象：Agent 外部能力的受控入口。
 *
 * 边界：工具 = 名字 + 描述 + 参数 schema + 执行函数。实现可以是
 * bash/shell 命令、文件操作、HTTP 请求、MCP Server 等；
 * 引擎只看到 schema 与 ToolResult，不关心执行细节。
 *
 * 例：bash 工具 = 接收 { command: string }，执行子进程并返回 stdout/stderr。
 */

import type { Awaitable, AgentLogger } from "./types.ts";

export interface ToolCall {
    id: string;
    name: string;
    arguments: Record<string, unknown>;
}

export interface ToolResult {
    /** 指向 ToolCall.id。 */
    callId: string;
    output: unknown;
    isError?: boolean;
    durationMs?: number;
}

/** 工具对外可见的声明（Provider 识别用它）。 */
export interface ToolSchema {
    name: string;
    description: string;
    /** JSON Schema。 */
    parameters?: Record<string, unknown>;
}

export interface ToolExecutionContext {
    sessionId?: string;
    signal?: AbortSignal;
    log?: AgentLogger["log"];
}

export interface AgentTool extends ToolSchema {
    execute(args: Record<string, unknown>, ctx: ToolExecutionContext): Awaitable<ToolResult>;
}

export interface ToolRegistry {
    register(tool: AgentTool): void;
    registerMany(tools: AgentTool[]): void;
    unregister(name: string): boolean;
    get(name: string): AgentTool | undefined;
    list(): AgentTool[];
    /** 按白名单过滤后的 schema 视图；缺省返回全部。 */
    toSchemas(whitelist?: string[]): ToolSchema[];
}
