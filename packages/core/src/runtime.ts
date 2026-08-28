/// Agent runtime contract

export interface CallMetadata {

    messageSources?: Array<"system" | "history" | "user" | "tool">;
    sessionId?: string;
    traceId?: string;
    tags?: Record<string, unknown>;
    memoryUsed?: boolean;
    memoryCount?: number;
}
