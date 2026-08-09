/**
 * 核心共享基础类型。此文件不依赖 core 内任何业务抽象。
 */

/** 同步或异步的返回值。 */
export type Awaitable<T> = T | Promise<T>;

/** 统一日志面：core 只声明契约，具体实现（console / pino / 无）由上层注入。 */
export interface AgentLogger {
    log(level: "debug" | "info" | "warn" | "error", message: string, data?: unknown): void;
}
