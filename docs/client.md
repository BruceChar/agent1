
# LLM Client & Observability 设计文档

## 1. 概述

本文档定义 LLM 调用链路中 **Client 装饰器层** 与 **可观测性** 的设计规范。核心原则是：

- **基础两层架构**：Application → Provider，Client 层是 **可选的 Provider 装饰器**，实现与 Provider 相同的接口，用于注入横切关注点。
- **可观测性是可插拔的横切关注点**：Telemetry、Logging、Alerting 均通过 Client 装饰器的 `CallHook` / `StreamCallHook` 机制注入，非必需，可整体移除。
- **零存储观测**：`LLMCallData` 只记录统计数字与元数据，不保留原始上下文内容。
- **流式独立生命周期**：流式调用拥有独立的 Hook 接口，首 token 时间（TTFT）作为一等指标。
- **调用身份贯穿**：每次逻辑调用由 Client 装饰器生成唯一 `callId`，贯穿所有 Hook 回调，确保有状态 Hook 能正确关联并发请求与重试尝试。

---

## 2. 架构

### 2.1 基础两层

```
┌─────────────────────────────────────────┐
│         Application Layer               │
│   - 业务编排（Agent / Chat / RAG）       │
│   - 构造消息列表，标记消息来源             │
│   - 消费流式输出（AsyncIterable）        │
├─────────────────────────────────────────┤
│         Provider Layer                  │
│   - LLMRequest / LLMResponse 协议对象   │
│   - 流式 Chunk 协议封装                  │
│   - 厂商 SDK 适配（OpenAI / Anthropic） │
│   - 原始 HTTP / SSE 调用                │
└─────────────────────────────────────────┘
```

`packages/core` 定义了 `Provider` 接口，`runtime` 直接依赖该接口。**无 Client 层时，系统仍可完整运行。**

### 2.2 可选装饰器层（Client）

Client 实现 `Provider` 接口，对 `runtime` 完全透明。它包装一个真实的 `Provider` 实例，并额外提供：

- 超时控制（connect / read）
- 重试策略（固定 / 指数退避）
- 错误映射（网络错误 → 业务码）
- 连接池管理
- Hook 调度（可观测性注入点）

```
┌─────────────────────────────────────────┐
│         Application Layer               │
├─────────────────────────────────────────┤
│    Client (implements Provider)         │
│  ┌─────────────────────────────────┐    │
│  │  Core:                          │    │
│  │    • 超时控制                   │    │
│  │    • 重试策略                   │    │
│  │    • 错误映射                   │    │
│  │    • callId 生成与传递          │    │
│  │                                 │    │
│  │  Extension Points (Hooks):      │    │
│  │    • LoggerHook                 │    │
│  │    • MetricsHook                │    │
│  │    • AlertingHook               │    │
│  │    • TelemetryHook              │    │
│  └─────────────────────────────────┘    │
│              │ 委托调用                 │
│              ▼                          │
│         Provider Instance               │
├─────────────────────────────────────────┤
│         Provider Layer                  │
└─────────────────────────────────────────┘
```

### 2.3 可观测性注入方式对比

| 方式                             | 优点                                                 | 缺点                                                 |
| -------------------------------- | ---------------------------------------------------- | ---------------------------------------------------- |
| **使用 Client 装饰器**     | 横切关注点集中管理，对业务透明，支持重试、超时等增强 | 需额外封装层                                         |
| **直接使用 Provider**      | 简单，无额外抽象                                     | 可观测性需在应用层或 Provider 实现中自行处理，易分散 |
| **包装单个 Provider 实例** | 灵活，可按需增强                                     | 每个 Provider 实例需单独包装，不便于统一管理         |

**推荐**：当需要可观测性、重试、超时等能力时，使用 Client 装饰器包裹 Provider。

---

## 3. Client 层设计

### 3.1 核心职责边界

Client 是 `Provider` 接口的装饰器，职责**仅限横切关注点**，不应包含任何业务逻辑：

| 职责              | 归属           | 反例（不应做）                  |
| ----------------- | -------------- | ------------------------------- |
| 超时与重试        | ✅ Client      | 不应修改消息内容                |
| 错误分类与映射    | ✅ Client      | 不应实现业务编排                |
| Hook 调度         | ✅ Client      | 不应直接写日志内容              |
| 连接池管理        | ✅ Client      | 不应解析 tool_call 结果         |
| Chunk 消费        | ❌ Application | Client 只负责透传 AsyncIterable |
| callId 生成与传递 | ✅ Client      | Hook 不应自行生成 callId        |

### 3.2 CallHook 与 StreamCallHook

Client 层定义两套无业务依赖的生命周期接口。**所有 Hook 方法均为异步（`Promise<void>`）**，因为观测操作本质上是 IO（写日志、上报 metrics、数据持久化）。

每个 Hook 方法的第一个参数统一为 `callId`，由 Client 层在每次逻辑调用开始时生成，用于关联同一次调用的所有尝试与回调。`callId` 是一个 UUID 字符串，对 Hook 实现完全透明。

#### 标准调用 Hook

用于 `client.call()`，支持重试：

```typescript
interface CallHook {
  /** 每次尝试发出前。允许修改 request（如注入 trace header） */
  onBefore?(callId: string, request: LLMRequest, attempt: number, baggage?: unknown): Promise<void>;
  
  /** 单次尝试成功后调用 */
  onAfter?(callId: string, response: LLMResponse, attempt: number, latencyMs: number): Promise<void>;
  
  /** 单次尝试失败、即将重试前调用 */
  onRetry?(callId: string, attempt: number, error: Error, nextDelayMs: number): Promise<void>;
  
  /** 所有尝试耗尽后调用 */
  onFail?(callId: string, error: Error, totalLatencyMs: number, totalAttempts: number): Promise<void>;
}
```

#### 流式调用 Hook

用于 `client.callStream()`，**不支持重试**：

```typescript
interface StreamCallHook {
  /** 请求发出 */
  onBefore?(callId: string, request: LLMRequest, baggage?: unknown): Promise<void>;
  
  /** 收到第一个 token。流式专用，非流式不会触发 */
  onFirstToken?(callId: string, latencyMs: number): Promise<void>;
  
  /** 流正常结束，携带聚合后的最终响应与总耗时 */
  onEnd?(callId: string, response: LLMResponse, totalLatencyMs: number): Promise<void>;
  
  /** 流中断（连接断开、SSE error、用户取消） */
  onFail?(callId: string, error: Error, totalLatencyMs: number): Promise<void>;
}
```

**流式不触发 `onRetry`**。流式一旦开始输出 chunk，已消费内容无法回滚。Client 层在连接建立前可重试，连接建立后任何中断直接走 `onFail`。

**不暴露 `onChunk`**。Hook 是生命周期观测，不是数据管道。Chunk 消费由 Application 层通过 `AsyncIterable` 自行处理。

### 3.3 调用生命周期

#### 标准调用

```
Application.call(request, baggage)
        │
        ▼
┌───────────────┐
│  Client.call  │
│  ───────────  │
│  callId = uuid│
│  attempt = 1  │
│  onBefore(callId, request, 1, baggage) ──► hooks（串行）
│  provider.call│
│  onAfter(callId, response, 1, latency) ──► hooks（并行）───► 返回
│      │        │
│   [error]     │
│      ▼        │
│  onRetry(callId, 1, error, delay) ──► hooks（并行）
│  [delay]      │
│  attempt = 2  │
│  onBefore(callId, request, 2, baggage)
│      ...      │
│      ▼        │
│  onFail(callId, error, totalLatency, totalAttempts) ──► hooks（并行）───► 抛异常
└───────────────┘
```

#### 流式调用

```
Application.callStream(request, baggage)
        │
        ▼
┌─────────────────┐
│ Client.callStream│
│  ─────────────  │
│  callId = uuid  │
│  onBefore(callId, request, baggage) ──► hooks（串行）
│  provider.callStream
│        │        │
│        ▼        │
│   [chunk 1]     │ ──► onFirstToken(callId, latencyMs) ──► hooks（并行）
│   [chunk 2..N]  │ ──► Application 消费
│        │        │
│   [done]        │
│   onEnd(callId, response, totalLatencyMs) ──► hooks（并行）───► 返回
│        │        │
│   [error]       │
│   onFail(callId, error, totalLatencyMs) ──► hooks（并行）───► 抛异常
└─────────────────┘
```

### 3.4 重试策略

- **标准调用**：支持可配置的重试次数与退避策略。`onRetry` 在每次重试前触发。
- **流式调用**：**连接建立后不可重试**。若在 `onBefore` 阶段（连接尚未建立）失败，Client 层内部可重试，但不触发 `onRetry` Hook（对 Hook 而言仍是一次 `onBefore`）。
- **幂等性**：Client 层不判断请求是否幂等，重试由配置决定。Application 层若需避免副作用，应在 `baggage` 中自行标记。

---

## 4. 可观测性设计

### 4.1 定位

可观测性**不是独立架构层**。Telemetry 模块是 `CallHook` / `StreamCallHook` 的一个实现，与 Logging、Metrics 平级。

**可移除性测试**：删除 `telemetry/` 目录后，Client 层与 Application 层应能正常编译运行。

### 4.2 LLMCallData

```typescript
export interface LLMCallData {
  readonly id: string;                    // 即 callId，由 Client 层生成
  readonly callType: 'chat' | 'streaming' | 'function_calling';
  readonly status: 'success' | 'error' | 'timeout' | 'cancelled';
  
  readonly providerName: string;
  readonly modelId: string;

  readonly timeline: {
    readonly requestedAt: Date;
    readonly firstTokenAt?: Date;        // 流式场景：首字到达时间
    readonly completedAt: Date;
    readonly durationMs: number;        // 端到端总耗时
    readonly timeToFirstTokenMs?: number; // 流式场景：TTFT
  };

  readonly tokens: {
    readonly input: number;             // 优先取 Provider 返回的 usage
    readonly output: number;
    readonly reasoning?: number;
    readonly total: number;
  };

  /** 输入成分分析：本轮新增 vs 历史复用 */
  readonly inputComposition: {
    readonly systemPromptTokens: number;
    readonly reusedContextTokens: number;
    readonly reusedMessageCount: number;
    readonly freshInputTokens: number;
    readonly freshMessageCount: number;
    readonly freshBreakdown: {
      readonly userQueryTokens: number;
      readonly toolResultTokens: number;
    };
  };

  /** Client 层弹性数据 */
  readonly resilience: {
    readonly retryCount: number;
    readonly totalAttempts: number;
    readonly finalAttemptSucceeded: boolean;
    readonly lastErrorCode?: string;
  };

  /** 流式专用指标 */
  readonly streamMetrics?: {
    readonly chunkCount: number;
    readonly totalStreamLatencyMs: number; // 首字到结束的时间
  };

  readonly error?: {
    readonly code: string;
    readonly message: string;
    readonly isRetryable: boolean;
  };

  readonly metadata: {
    readonly sessionId?: string;
    readonly traceId?: string;
    readonly tags: Record<string, unknown>;
    /** 当 token 统计为估算值时标记为 true（Provider 未提供 usage） */
    readonly usageEstimated?: boolean;
    /** 当 inputComposition 因 baggage 缺失或不一致而降级为全 0 时标记为 false */
    readonly inputCompositionAvailable?: boolean;
  };
}
```

### 4.3 输入成分分析（Input Composition）

**问题**：区分"本轮新增输入"与"历史复用上下文"。

**方案**：Application 层在构造请求时，通过 `baggage` 标记每条消息的来源。TelemetryHook 读取标记，结合 tokenizer 估算各分类的 token 数。

```typescript
// Application 层传入的 baggage 结构（Telemetry 模块定义）
interface TelemetryBaggage {
  messageSources: Array<'system' | 'history' | 'user' | 'tool'>;
  sessionId?: string;
  traceId?: string;
  tags?: Record<string, unknown>;
}
```

**计算逻辑：**

- `system` → `systemPromptTokens`
- `history` → `reusedContextTokens`
- `user` → `freshBreakdown.userQueryTokens`
- `tool` → `freshBreakdown.toolResultTokens`

**降级策略**：若 `baggage` 缺失或 `messageSources` 长度与 `messages` 不一致，`inputComposition` 各字段记为 `0`，`tokens.input` 仍记录总量，同时在 `metadata.inputCompositionAvailable` 标记为 `false`。不抛异常，不阻断调用。

### 4.4 与 Application 层的协作契约

| 职责            | Application                            | TelemetryHook                                  |
| --------------- | -------------------------------------- | ---------------------------------------------- |
| 标记消息来源    | ✅ 必须提供`messageSources`          | ❌ 不推断                                      |
| Token 估算      | ❌                                     | ✅ 统一实现（tiktoken / js-tiktoken）          |
| 数据持久化      | ❌                                     | ✅ Collector 负责                              |
| 生成 Call ID    | ❌                                     | ❌（由 Client 层生成，TelemetryHook 直接使用） |
| 流式 chunk 消费 | ✅ Application 通过 AsyncIterable 消费 | ❌ Hook 不处理 chunk                           |

### 4.5 数据流

```
Application
  │
  ├── 构造 messages[]
  ├── 标记 messageSources[]
  ├── 生成 sessionId / traceId
  │
  ▼
Client.call(request, baggage)
  │
  ├── callId = uuid()
  │
  ├── attempt=1
  │     onBefore(callId, request, 1, baggage) ──► TelemetryHook.initState(callId)
  │     provider.call(request)
  │     onAfter(callId, response, 1, latency) ──► TelemetryHook.buildAndCollect(callId)
  │
  ├── [error & retryable]
  │     onRetry(callId, 1, error, delay) ──► TelemetryHook.recordRetry(callId)
  │
  ├── attempt=2
  │     onBefore(callId, request, 2, baggage)
  │     ...
  │
  └── [final error]
        onFail(callId, error, totalLatency, 3) ──► TelemetryHook.buildErrorData(callId)
```

---

## 5. Hook 实现指南

### 5.1 注册与实例化

通过构造函数显式注入，无魔法发现机制：

```typescript
const client = new LLMClient(provider, {
  maxRetries: 3,
  timeoutMs: 30000,
  callHooks: [
    new LoggerHook({ level: 'debug' }),
    new MetricsHook(prometheusClient),
    new AlertingHook(alertService, { onErrorCodes: ['RATE_LIMIT'] }),
    new LLMCallTelemetryHook(callDataCollector, tokenizer),
  ],
  streamHooks: [
    new LoggerHook({ level: 'debug' }),
    new StreamTelemetryHook(callDataCollector, tokenizer),
  ]
});
```

**为什么不用 EventEmitter / 字符串事件？**

- 类型安全：接口方法在编译期检查，重构时不易碎。
- 执行顺序可控：数组顺序即执行顺序。
- 依赖注入友好：构造函数明确声明依赖。
- 测试友好：可注入 `FakeHook` 做断言。
- 身份贯穿：`callId` 参数由接口强制传递，有状态 Hook 无需自行猜测。

### 5.2 执行策略

| 阶段             | 执行方式                                 | 错误策略                                |
| ---------------- | ---------------------------------------- | --------------------------------------- |
| `onBefore`     | **串行**（按数组顺序）             | 单个失败不阻断后续 Hook，记录错误并继续 |
| `onAfter`      | **并行**（`Promise.allSettled`） | 完全隔离，失败不影响其他 Hook           |
| `onRetry`      | **并行**                           | 完全隔离                                |
| `onFail`       | **并行**                           | 完全隔离                                |
| `onFirstToken` | **并行**                           | 完全隔离                                |
| `onEnd`        | **并行**                           | 完全隔离                                |

```typescript
// onBefore 串行（允许修改 request）
for (const hook of hooks) {
  try {
    await hook.onBefore?.(callId, request, attempt, baggage);
  } catch (err) {
    this.emitHookError(hook, 'onBefore', err); // 记录但继续
  }
}

// onAfter / onRetry / onFail / onFirstToken / onEnd 并行
await Promise.allSettled(
  hooks.map(hook => 
    hook.onAfter?.(callId, response, attempt, latency).catch(err => {
      this.emitHookError(hook, 'onAfter', err);
    })
  )
);
```

> **注意**：`onBefore` 串行执行，多个 Hook 均可修改 `request`。后续 Hook 的修改可能覆盖先前 Hook 的修改。实现 Hook 时应只添加/更新自己负责的字段，避免破坏其他 Hook 或主请求结构。

### 5.3 有状态 Hook 的内存安全

单个 Hook 实例可被多个并发调用共享，内部状态必须通过 `callId` 隔离。

**强制要求**：有状态 Hook（如 TelemetryHook）必须实现 TTL 清理机制，防止 `onAfter` / `onFail` 未被触发（如进程 SIGKILL）时的内存泄漏。

```typescript
class LLMCallTelemetryHook implements CallHook {
  private inflight = new Map<string, { requestedAt: number; ... }>();

  constructor() {
    // 5 分钟 TTL，每分钟清理一次
    setInterval(() => {
      const now = Date.now();
      for (const [callId, state] of this.inflight) {
        if (now - state.requestedAt > 300_000) {
          this.inflight.delete(callId);
        }
      }
    }, 60_000);
  }
}
```

### 5.4 示例：LoggerHook

```typescript
class LoggerHook implements CallHook, StreamCallHook {
  constructor(private logger: Logger) {}

  async onBefore(callId: string, req: LLMRequest, attempt: number) {
    this.logger.debug({ callId, attempt, model: req.model }, 'LLM request');
  }

  async onAfter(callId: string, res: LLMResponse, attempt: number, latencyMs: number) {
    this.logger.info({ callId, attempt, latencyMs, tokens: res.usage }, 'LLM response');
  }

  async onFirstToken(callId: string, latencyMs: number) {
    this.logger.info({ callId, latencyMs }, 'First token received');
  }
}
```

### 5.5 示例：TelemetryHook（完整状态管理）

```typescript
interface CallState {
  callId: string;
  requestedAt: number;
  baggage?: TelemetryBaggage;
  attempts: Array<{
    attempt: number;
    startedAt: number;
    endedAt?: number;
    latencyMs?: number;
    response?: LLMResponse;
    error?: Error;
  }>;
  firstTokenAt?: number;
  chunkCount?: number;
}

class LLMCallTelemetryHook implements CallHook, StreamCallHook {
  private inflight = new Map<string, CallState>();

  constructor(
    private collector: CallDataCollector,
    private tokenizer: TokenEstimator
  ) {}

  // ----- CallHook -----
  async onBefore(callId: string, req: LLMRequest, attempt: number, baggage?: unknown) {
    if (attempt === 1) {
      // 首次尝试时初始化状态
      this.inflight.set(callId, {
        callId,
        requestedAt: Date.now(),
        baggage: baggage as TelemetryBaggage | undefined,
        attempts: []
      });
    }
    // 记录本次尝试开始
    const state = this.inflight.get(callId);
    state?.attempts.push({
      attempt,
      startedAt: Date.now()
    });
  }

  async onAfter(callId: string, res: LLMResponse, attempt: number, latencyMs: number) {
    const state = this.inflight.get(callId);
    if (!state) return;

    // 更新尝试记录
    const attemptInfo = state.attempts.find(a => a.attempt === attempt);
    if (attemptInfo) {
      attemptInfo.endedAt = Date.now();
      attemptInfo.latencyMs = latencyMs;
      attemptInfo.response = res;
    }

    // 仅最终成功时构建并采集（假设最后一次尝试成功）
    const callData = this.buildCallData({ state, response: res, status: 'success', finalAttemptSucceeded: true });
    await this.collector.collect(callData);
    this.inflight.delete(callId);
  }

  async onRetry(callId: string, attempt: number, error: Error, nextDelayMs: number) {
    const state = this.inflight.get(callId);
    if (!state) return;
    const attemptInfo = state.attempts.find(a => a.attempt === attempt);
    if (attemptInfo) {
      attemptInfo.error = error;
    }
  }

  async onFail(callId: string, error: Error, totalLatencyMs: number, totalAttempts: number) {
    const state = this.inflight.get(callId);
    if (!state) return;

    const callData = this.buildCallData({
      state,
      error,
      status: 'error',
      finalAttemptSucceeded: false,
      totalAttempts,
      totalLatencyMs
    });
    await this.collector.collect(callData);
    this.inflight.delete(callId);
  }

  // ----- StreamCallHook -----
  async onFirstToken(callId: string, latencyMs: number) {
    const state = this.inflight.get(callId);
    if (state) {
      state.firstTokenAt = Date.now();
    }
  }

  async onEnd(callId: string, res: LLMResponse, totalLatencyMs: number) {
    const state = this.inflight.get(callId);
    if (!state) return;

    // 流式调用可能没有 usage，需标记估算
    const usageEstimated = !res.usage;
    const callData = this.buildCallData({
      state,
      response: res,
      status: 'success',
      finalAttemptSucceeded: true,
      usageEstimated
    });
    await this.collector.collect(callData);
    this.inflight.delete(callId);
  }

  // 流式 onFail 与标准 onFail 签名不同（没有 totalAttempts），需要区分
  async onFailStream(callId: string, error: Error, totalLatencyMs: number) {
    // 实际实现时可以重载或使用不同方法名
  }

  private buildCallData(params: {
    state: CallState;
    response?: LLMResponse;
    error?: Error;
    status: 'success' | 'error';
    finalAttemptSucceeded: boolean;
    totalAttempts?: number;
    totalLatencyMs?: number;
    usageEstimated?: boolean;
  }): LLMCallData {
    // ... 组装 LLMCallData，包括 inputComposition 分析（基于 state.baggage）
  }
}
```

**说明**：示例中 `onFail` 在流式与标准调用中签名不同（标准调用有 `totalAttempts`，流式没有）。实际实现可将标准调用与流式 Hook 分开实现，或通过方法重载处理。核心是使用 `callId` 关联状态。

---

## 6. 边界与约束

### 6.1 错误隔离

- Hook 抛异常**不得影响**主链路。
- `onBefore` 串行执行时，单个 Hook 失败后续 Hook 仍继续执行。
- 所有并行阶段（`onAfter` / `onRetry` / `onFail` / `onFirstToken` / `onEnd`）使用 `allSettled`，各 Hook 副作用相互隔离。

### 6.2 流式响应

- 流式调用使用独立的 `StreamCallHook`。
- `onFirstToken` 在收到第一个非空数据块（有效 chunk）时触发，时间戳应在 Client 层从 Provider 层接收到该 chunk 时立即记录，避免内部缓冲造成延迟。
- `onEnd` 在流正常关闭后触发，携带**聚合后的完整响应**（含最终 usage，若可用）。若 Provider 未提供 usage，则 token 统计基于 tokenizer 估算，并在 `metadata.usageEstimated` 标记为 `true`。
- 流式场景下 `LLMCallData.resilience.retryCount` 恒为 `0`。
- 若流中途断开，已消费的 chunk 不会回滚，直接触发 `onFail`。

### 6.3 Token 估算偏差

- `tokens.input` / `tokens.output` **优先使用 Provider 返回的 `usage`**。
- 若 Provider 未返回（如某些本地模型或流式中断），fallback 到 tokenizer 估算，并在 `metadata.usageEstimated` 标记为 `true`。
- `inputComposition` 的拆分**始终基于 tokenizer 估算**，可能与 Provider 实际计费存在偏差。文档与报表中须注明"估算值，非计费依据"。

### 6.4 可移除性

- `TelemetryBaggage` 和 `LLMCallData` 类型定义在 `shared/types/` 或 Application 层可访问的公共位置，**不得放在 `telemetry/` 目录内**。
- Application 层对 Telemetry 模块的依赖仅限于**可选的 baggage 构造**，不应有直接的 `import { TelemetryHook }`。
- 删除 `telemetry/` 目录后，项目应能正常编译运行，仅缺失观测数据。

### 6.5 背压与降级

- `collector.collect()` 必须是**异步 fire-and-forget**，不阻塞主链路。
- Collector 接口应定义降级策略：
  - **丢弃**：队列满或后端不可用时直接丢弃（适用于高吞吐场景）。
  - **采样**：按概率采样上报（适用于成本敏感场景）。
  - **阻塞**：仅用于测试环境，生产环境禁止。
- 默认策略为**丢弃 + 本地日志兜底**，避免观测系统故障拖垮主链路。

### 6.6 重试时的 InputComposition 语义

- `inputComposition` 记录的是**首次请求时的输入构成**。
- 重试时 Client 层不会修改消息内容（当前设计下），因此各次尝试的输入构成相同。
- 若未来 Client 层支持"重试时自动裁剪上下文"或"更换模型"，TelemetryHook 应基于**最后一次成功尝试**的输入计算 `inputComposition`，并在 `metadata` 中标记 `inputModifiedOnRetry: true`。

### 6.7 callId 的生成与传递

- `callId` 由 Client 层在每次逻辑调用开始时使用 UUID 生成。
- `callId` 在标准调用中贯穿所有尝试（重试时保持不变），在流式调用中贯穿整个流生命周期。
- Hook 实现不得自行生成或修改 `callId`，只能作为关联键使用。
- `callId` 可被 Application 层通过返回值或特定回调获取（如需在业务侧关联），但设计上不应强制。

---

## 7. 总结

本设计将 Client 定位为 **可选的 Provider 装饰器**，不改变基础两层架构。可观测性通过 Hook 机制注入到该装饰器中，从而在保持业务代码简洁的同时，提供集中、可插拔的横切能力。若项目无需重试、超时等增强，可直接使用 Provider，此时可观测性需以其他方式实现。所有 Hook 回调通过 `callId` 关联，确保并发与重试场景下的状态一致性。整体方案具备错误隔离、可移除、降级友好等特性，适合生产环境使用。
