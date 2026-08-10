/**
 * 工具调用的数据契约：模型发出的调用与回填结果（Provider 面）。
 * Capability 统一抽象见 capability.ts。
 */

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
