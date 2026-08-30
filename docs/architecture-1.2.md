
# LLM Runtime 架构设计文档（成本可观测性增强版）

版本：v1.2
日期：2026-08-30
状态：设计稿
核心焦点：**细粒度成本追踪、可观测性、通用步骤抽象**，面向 Coding Agent 场景

---

## 一、设计目标

为上层业务系统提供一个稳定、可观测、可扩展的 LLM 调用基础设施。核心诉求：

1. **Provider 无关**：业务代码不感知底层是 OpenAI、Kimi 还是 DeepSeek，切换模型只需改配置。
2. **状态可控**：对话上下文不是黑盒，Runtime 拥有完整读写、分支、回溯能力。
3. **横切面可插拔**：观测、预算、A/B 测试、安全策略等以非侵入方式接入。
4. **成本可量化**：每次调用、每个步骤、每个任务的成本清晰可见，支持任务前预估与任务后分析。
5. **执行单元通用化**：步骤（Step）不仅限于模型调用和工具调用，可扩展至 MCP 请求、网络请求、自定义操作等。

---

## 二、核心思想

- Provider 是执行器，Runtime 是编排器，Platform 是治理层。
- 成本追踪贯穿 Session → Turn → Step 三个层级，每个层级都能看到成本与 Token 消耗。
- Token 统计分离为**Provider 权威数据**和 **Runtime 本地估算**，两者可交叉验证。
- **Provider 契约使用 interface**，保证实现的灵活性和可替换性；不强制继承特定基类。
- **Step 为通用容器**，通过 `type` 字段区分具体执行类别，并允许自定义扩展。

---

## 三、分层抽象：Session → Turn → Step

### 概念定义

- **Session（Run）**：用户发起的一次完整交互，可能包含多个独立任务。
- **Turn**：Session 内的一个独立任务，有明确目标与边界。可由用户输入、Agent 自分解、工具结果驱动。
- **Step**：Turn 内的最小执行单元，可以是 **LLM 调用**、**工具调用**、**MCP 请求**、**网络请求** 或任何自定义操作。成本统计与事件追踪的原子单位。

### 层级关系示意图

```
Session (Run)
├── Turn 1 (task: implement feature A)
│   ├── Step 1.1 (LLM call)
│   ├── Step 1.2 (Tool call)
│   ├── Step 1.3 (MCP request)       # 可扩展
│   └── ...
├── Turn 2 (task: write tests)
│   ├── Step 2.1 (LLM call)
│   └── ...
└── ...
```

---

## 四、核心数据模型

### 4.1 基础类型

```typescript
type ID = string;               // 唯一标识
type Timestamp = string;        // ISO 8601 时间戳
type Currency = string;         // ISO 4217 货币代码
type Status = 'running' | 'completed' | 'failed' | 'cancelled';
```

### 4.2 Session

```typescript
interface Session {
  sessionId: ID;
  startTime: Timestamp;
  endTime?: Timestamp;
  status: Status;
  turns: Turn[];
  totalCost: CostSummary;        // 聚合成本
  totalTokens: TokenUsage;       // 聚合 Token
}
```

### 4.3 Turn

```typescript
interface Turn {
  turnId: ID;
  sessionId: ID;
  index: number;
  goal: string;                 // 任务目标描述
  trigger: 'user' | 'agent' | 'tool_result';
  steps: Step[];
  cost: CostSummary;
  tokens: TokenUsage;
  status: Status;
  startTime: Timestamp;
  endTime?: Timestamp;
}
```

### 4.4 Step（通用化设计）

`Step` 是一个通用容器，`type` 字段标识执行类别，可扩展自定义类型。预定义类型包括 `llm_call`、`tool_call`，并预留 `mcp_request`、`network_request` 等。

```typescript
/**
 * Generic step interface that can represent any execution unit.
 * Custom step types can be added by assigning a unique string to `type`
 * and providing the corresponding payload in `payload`.
 */
interface Step {
  stepId: ID;
  turnId: ID;
  index: number;

  /**
   * Type of the step.
   * Predefined: 'llm_call' | 'tool_call' | 'mcp_request' | 'network_request'.
   * Custom types can use any string.
   */
  type: string;

  /**
   * Optional payload specific to the step type.
   * For 'llm_call', this should be a ModelCall object.
   * For 'tool_call', this should be a ToolCall object.
   * For custom types, this can be any data structure.
   */
  payload?: unknown;

  /** Cost of this step. */
  cost: CostSummary;

  /** Start timestamp. */
  startTime: Timestamp;

  /** End timestamp. */
  endTime?: Timestamp;
}
```

**辅助接口（可选，用于类型安全）**：

```typescript
/** Step specifically for LLM calls. */
interface LLMCallStep extends Step {
  type: 'llm_call';
  payload: ModelCall;   // 更具体的 payload
}

/** Step specifically for tool calls. */
interface ToolCallStep extends Step {
  type: 'tool_call';
  payload: ToolCall;
}

/** Step for MCP requests (placeholder). */
interface MCPRequestStep extends Step {
  type: 'mcp_request';
  payload: {
    serverName: string;
    toolName: string;
    arguments: Record<string, unknown>;
    result?: unknown;
    latencyMs?: number;
  };
}

/** Step for arbitrary network requests (placeholder). */
interface NetworkRequestStep extends Step {
  type: 'network_request';
  payload: {
    url: string;
    method: string;
    statusCode?: number;
    latencyMs?: number;
  };
}
```

> **设计说明**：
> 使用 `string` 作为 `type` 的类型，保证开放性。具体的 `payload` 结构可根据类型自定义，框架不强制约束，由实现方自行定义和解析。

### 4.5 ModelCall 与 ToolCall

```typescript
interface ModelCall {
  callId: ID;
  providerId: string;
  model: string;
  request: StandardRequest;
  responseSummary: {
    success: boolean;
    error?: ProviderError;
    usage?: TokenUsage;
  };
  tokenUsage: TokenUsage;
  cost: CostSummary;
  latencyMs: number;
  startTime: Timestamp;
  endTime?: Timestamp;
}

interface ToolCall {
  toolCallId: ID;
  toolName: string;
  arguments: Record<string, unknown>;
  result: unknown;
  cost: CostSummary;
  latencyMs: number;
  startTime: Timestamp;
  endTime?: Timestamp;
}
```

---

## 五、Token 与成本模型

### 5.1 Token 数据来源分离

**关键设计**：Token 统计分为两个独立部分：

- **Provider 权威数据**（`provider`）：由 LLM 厂商返回，响应结束后可用，用于成本结算与精确统计。
- **Runtime 本地估算**（`inputBreakdown`）：由 Runtime 使用本地 tokenizer 在请求发出前计算，用于预检、提示词优化和交叉验证。

```typescript
interface TokenUsage {
  /** 厂商权威数据，响应完成后可用 */
  provider: {
    inputTokens: number;          // 总输入 tokens
    outputTokens: number;         // 总输出 tokens
    cachedInputTokens: number;    // 缓存命中的输入 tokens
    reasoningTokens: number;      // 推理过程 tokens
    textTokens: number;           // 纯文本输出 tokens
    totalTokens: number;          // 总 tokens
  };

  /** Runtime 本地输入分类估算，请求前即可用 */
  inputBreakdown: {
    systemTokens: number;         // 系统提示词 tokens
    contextTokens: number;        // 历史上下文 tokens
    newInputTokens: number;       // 本次新增输入 tokens（用户消息或工具结果）
    estimatedInputTokens: number; // 上述三者之和，可能与 provider.inputTokens 有偏差
    deviationFromProvider?: number; // 与 provider.inputTokens 的差值（若已知）
  };

  totalTokens: number;            // 便捷访问，等于 provider.totalTokens
}
```

> **为什么分离？**
>
> - **生命周期不同**：`inputBreakdown` 在请求发出前就绪，可用于预检；`provider` 在响应后才可用。
> - **精度不同**：`provider` 是厂商精确计量，`inputBreakdown` 是本地估算，可交叉验证 tokenizer 精度。
> - **用途不同**：成本结算只用 `provider`，提示词优化用 `inputBreakdown`。

### 5.2 CostSummary

```typescript
interface CostSummary {
  cachedInputCost: number;         // 缓存输入成本
  uncachedInputCost: number;       // 未缓存输入成本
  inputCost: number;               // 总输入成本 = cached + uncached
  outputCost: number;              // 输出成本
  totalCost: number;               // 总成本
  currency: Currency;              // 货币代码
}
```

成本计算只依赖 `provider` 数据和价格表，不涉及本地估算。

### 5.3 价格模型

```typescript
interface ModelPrice {
  inputPer1K: number;              // 每 1K 输入 tokens 价格
  outputPer1K: number;             // 每 1K 输出 tokens 价格
  cachedInputPer1K?: number;       // 每 1K 缓存输入 tokens 价格（缺省时同 input）
  currency: Currency;
}
```

---

## 六、成本预估

在任务执行前，Runtime 可基于历史数据或静态启发式预估成本，用户据此决定是否执行。

```typescript
interface CostEstimate {
  expectedTotalCost: number;
  minTotalCost: number;
  maxTotalCost: number;
  currency: Currency;
  breakdown: {
    turns: number;
    averageStepsPerTurn: number;
    modelCalls: number;
    toolCalls: number;
    averageInputTokensPerCall: number;
    averageOutputTokensPerCall: number;
    perTurn: TurnCostEstimate[];
  };
  confidence: 'low' | 'medium' | 'high';
}

interface TurnCostEstimate {
  turnIndex: number;
  modelCalls: number;
  toolCalls: number;
  avgInputTokensPerCall: number;
  avgOutputTokensPerCall: number;
  cost: CostSummary;
}
```

---

## 七、事件系统

### 7.1 Provider 原始事件

Provider 将厂商响应解析为统一事件流，Runtime 消费并聚合。

```typescript
type ProviderEvent =
  | { type: 'message_start'; role: 'assistant' }
  | { type: 'message_end' }
  | { type: 'text_delta'; delta: string }
  | { type: 'reasoning_delta'; delta: string }
  | { type: 'tool_call_start'; toolCallId: string; name: string }
  | { type: 'tool_call_delta'; toolCallId: string; delta: string }
  | { type: 'tool_call_end'; toolCallId: string; arguments: string }
  | { type: 'error'; error: ProviderError }
  | { type: 'done'; usage?: ProviderUsage; metadata?: Record<string, unknown> };
```

### 7.2 成本事件（Runtime 发出）

```typescript
type CostEvent =
  | { type: 'step_cost'; sessionId: ID; turnId: ID; stepId: ID; cost: CostSummary; usage?: TokenUsage; timestamp: Timestamp }
  | { type: 'turn_cost'; sessionId: ID; turnId: ID; cost: CostSummary; usage: TokenUsage; timestamp: Timestamp }
  | { type: 'session_cost'; sessionId: ID; cost: CostSummary; usage: TokenUsage; timestamp: Timestamp };
```

Step 成本事件实时推送，Turn 与 Session 成本事件在对应层级结束时推送。

---

## 八、Provider 契约（Interface）

**设计选择**：使用 `interface` 定义 Provider 契约，而非抽象类（abstract class）。理由如下：

- **结构类型系统**：TypeScript 的 interface 基于结构兼容，Provider 实现不需要显式继承，只需满足形状即可，解耦性更强。
- **灵活性**：接口允许实现类自由选择基类、混入其他逻辑，且可被多个不相关的类实现。
- **可组合性**：Provider 可以组合多个接口（如同时实现 `Retryable`、`Observable` 等），避免继承链限制。
- **简单直接**：当前 Provider 不需要共享任何实现细节，抽象类带来的代码复用优势不存在，因此接口是更轻量的选择。

```typescript
interface Provider {
  /** Returns the capabilities of this provider instance. */
  getCapabilities(): ProviderCapabilities;

  /**
   * Executes a standardized request and returns an async iterable of provider events.
   * The implementation handles network I/O, retries, and parsing into standard events.
   */
  execute(request: StandardRequest): AsyncIterable<ProviderEvent>;
}
```

`ProviderCapabilities` 及其他相关类型定义见下文完整类型代码。

---

## 九、完整类型定义（TypeScript）

以下为完整类型代码，注释均为英文。

```typescript
/**
 * LLM Runtime — Core Type Definitions
 * Version: 1.2
 * Description: Shared contracts for the runtime, providers, and observability layers.
 * All fields are documented with English comments.
 *
 * Changelog v1.2:
 * - Step is now a generic container with extensible `type` string.
 * - Provider contract is defined as an interface, not an abstract class.
 */

// =============================================================================
// Basic Primitives
// =============================================================================

/** Unique identifier for a session, turn, step, or call. */
type ID = string;

/** ISO 8601 timestamp string (e.g., "2026-08-30T12:00:00Z"). */
type Timestamp = string;

/** Currency code in ISO 4217 format (e.g., "USD", "CNY"). */
type Currency = string;

/** Status of a long-running entity. */
type Status = 'running' | 'completed' | 'failed' | 'cancelled';

// =============================================================================
// Token Accounting
// =============================================================================

/**
 * Token usage for a single model call, separated into provider-reported
 * authoritative data and runtime-computed input breakdown.
 */
interface TokenUsage {
  /**
   * Authoritative usage data from the LLM provider.
   * Available only after the response has completed.
   */
  provider: {
    /** Total number of tokens in the input (prompt). */
    inputTokens: number;
    /** Total number of tokens in the output (completion). */
    outputTokens: number;
    /** Number of input tokens served from the provider's cache. */
    cachedInputTokens: number;
    /** Tokens generated as reasoning/chain-of-thought (if supported). */
    reasoningTokens: number;
    /** Tokens generated as plain text output (outputTokens - reasoningTokens). */
    textTokens: number;
    /** Sum of input and output tokens. */
    totalTokens: number;
  };

  /**
   * Runtime-computed breakdown of input tokens by content category.
   * Available before the request is sent (pre-flight).
   * Uses a local tokenizer; may deviate from provider.inputTokens.
   */
  inputBreakdown: {
    /** Tokens for system prompt messages. */
    systemTokens: number;
    /** Tokens for historical context (prior messages, retrieved snippets). */
    contextTokens: number;
    /** Tokens introduced as new input in this request (user message or tool results). */
    newInputTokens: number;
    /** Sum of systemTokens + contextTokens + newInputTokens. */
    estimatedInputTokens: number;
    /** Signed difference between estimatedInputTokens and provider.inputTokens (if available). */
    deviationFromProvider?: number;
  };

  /** Convenience accessor: equals provider.totalTokens. */
  totalTokens: number;
}

/** Aggregated token usage across a turn, session, or other grouping. */
type TokenUsageSummary = TokenUsage;

// =============================================================================
// Cost Accounting
// =============================================================================

/** Detailed cost breakdown for a model call or tool call. */
interface CostSummary {
  /** Cost incurred by cached input tokens (often cheaper than uncached). */
  cachedInputCost: number;
  /** Cost incurred by uncached input tokens. */
  uncachedInputCost: number;
  /** Total input cost = cachedInputCost + uncachedInputCost. */
  inputCost: number;
  /** Cost incurred by output tokens. */
  outputCost: number;
  /** Total cost = inputCost + outputCost. */
  totalCost: number;
  /** Currency code (ISO 4217). */
  currency: Currency;
}

/** Aggregated cost across a turn, session, or other grouping. */
type CostSummaryAggregate = CostSummary;

// =============================================================================
// Message & Request Models
// =============================================================================

/** Role of a message in a conversation. */
type MessageRole = 'system' | 'user' | 'assistant' | 'tool';

/** Definition of a tool call requested by the assistant. */
interface StandardToolCall {
  id: string;
  type: 'function';
  function: {
    name: string;
    arguments: string; // JSON string
  };
}

/** Content of a message. Can be plain text or multimodal content. */
type MessageContent = string | MultimodalContent[];

/** Multimodal content block. */
interface MultimodalContent {
  type: 'text' | 'image_url' | 'audio' | 'video';
  [key: string]: unknown;
}

/** Standard message format used by the runtime and providers. */
interface StandardMessage {
  role: MessageRole;
  content: MessageContent | null;
  toolCalls?: StandardToolCall[];  // for assistant messages
  toolCallId?: string;              // for tool messages
  name?: string;                    // optional tool name
}

/** JSON Schema for tool parameters. */
interface JSONSchema {
  type: 'object';
  properties: Record<string, unknown>;
  required?: string[];
  additionalProperties?: boolean;
  [key: string]: unknown;
}

/** Definition of a tool that can be called by the model. */
interface ToolDefinition {
  type: 'function';
  function: {
    name: string;
    description: string;
    parameters: JSONSchema;
  };
}

/** Generation parameters. */
interface GenerationParams {
  temperature?: number;
  maxTokens?: number;
  topP?: number;
  stopSequences?: string[];
  frequencyPenalty?: number;
  presencePenalty?: number;
  [key: string]: unknown;
}

/** Standardized request sent from the runtime to a provider. */
interface StandardRequest {
  requestId: string;
  model: string;
  messages: StandardMessage[];
  params: GenerationParams;
  tools?: ToolDefinition[];
  toolChoice?: 'auto' | 'none' | 'required';
  stream?: boolean;
  providerOptions?: Record<string, unknown>;
}

// =============================================================================
// Provider Capabilities & Pricing
// =============================================================================

/** Pricing information for a model. */
interface ModelPrice {
  inputPer1K: number;
  outputPer1K: number;
  cachedInputPer1K?: number;
  currency: Currency;
}

/** Capabilities of a specific model. */
interface ModelCapability {
  model: string;
  contextWindow: number;
  supportsStreaming: boolean;
  supportsTools: boolean;
  supportsReasoning: boolean;
  pricing: ModelPrice;
  metadata?: Record<string, unknown>;
}

/** Complete capability declaration of a provider. */
interface ProviderCapabilities {
  providerId: string;
  models: ModelCapability[];
  metadata?: Record<string, unknown>;
}

// =============================================================================
// Provider Events
// =============================================================================

/** Error categories. */
type ProviderErrorCategory =
  | 'rate_limit'
  | 'timeout'
  | 'server_error'
  | 'client_error'
  | 'auth_error'
  | 'unknown';

/** Standardized provider error. */
interface ProviderError {
  category: ProviderErrorCategory;
  statusCode?: number;
  message: string;
  code?: string;
  retryable: boolean;
  details?: unknown;
}

/** Detailed usage info returned by provider (if available). */
interface ProviderUsage {
  promptTokens: number;
  completionTokens: number;
  totalTokens: number;
  cachedTokens?: number;
  reasoningTokens?: number;
  promptTokensDetails?: {
    system?: number;
    user?: number;
    context?: number;
    cached?: number;
  };
  completionTokensDetails?: {
    text?: number;
    reasoning?: number;
  };
}

/** Union of provider events. */
type ProviderEvent =
  | { type: 'message_start'; role: 'assistant' }
  | { type: 'message_end' }
  | { type: 'text_delta'; delta: string }
  | { type: 'reasoning_delta'; delta: string }
  | { type: 'tool_call_start'; toolCallId: string; name: string }
  | { type: 'tool_call_delta'; toolCallId: string; delta: string }
  | { type: 'tool_call_end'; toolCallId: string; arguments: string }
  | { type: 'error'; error: ProviderError }
  | { type: 'done'; usage?: ProviderUsage; metadata?: Record<string, unknown> };

// =============================================================================
// Runtime Cost Events
// =============================================================================

/** Cost event for a single step. */
interface StepCostEvent {
  type: 'step_cost';
  sessionId: ID;
  turnId: ID;
  stepId: ID;
  cost: CostSummary;
  usage?: TokenUsage;   // present for llm_call steps
  timestamp: Timestamp;
}

/** Cost event for a turn. */
interface TurnCostEvent {
  type: 'turn_cost';
  sessionId: ID;
  turnId: ID;
  cost: CostSummary;
  usage: TokenUsage;
  timestamp: Timestamp;
}

/** Cost event for a session. */
interface SessionCostEvent {
  type: 'session_cost';
  sessionId: ID;
  cost: CostSummary;
  usage: TokenUsage;
  timestamp: Timestamp;
}

/** Union of cost events. */
type CostEvent = StepCostEvent | TurnCostEvent | SessionCostEvent;

// =============================================================================
// Hierarchical Execution Model
// =============================================================================

/** Detailed record of a model call. */
interface ModelCall {
  callId: ID;
  providerId: string;
  model: string;
  request: StandardRequest;
  responseSummary: {
    success: boolean;
    error?: ProviderError;
    usage?: TokenUsage;
  };
  tokenUsage: TokenUsage;
  cost: CostSummary;
  latencyMs: number;
  startTime: Timestamp;
  endTime?: Timestamp;
}

/** Detailed record of a tool call. */
interface ToolCall {
  toolCallId: ID;
  toolName: string;
  arguments: Record<string, unknown>;
  result: unknown;
  cost: CostSummary;
  latencyMs: number;
  startTime: Timestamp;
  endTime?: Timestamp;
}

/**
 * Generic step interface that can represent any execution unit.
 * Use `type` to identify the kind of step, and `payload` to store type-specific data.
 * Predefined types: 'llm_call', 'tool_call', 'mcp_request', 'network_request'.
 * Custom types can be any string.
 */
interface Step {
  /** Unique identifier for the step. */
  stepId: ID;
  /** ID of the turn this step belongs to. */
  turnId: ID;
  /** Index of the step within its turn (0-based). */
  index: number;
  /** Type of the step (e.g., 'llm_call', 'tool_call', 'mcp_request', or custom). */
  type: string;
  /** Optional payload specific to the step type. */
  payload?: unknown;
  /** Cost of this step. */
  cost: CostSummary;
  /** Start timestamp. */
  startTime: Timestamp;
  /** End timestamp. */
  endTime?: Timestamp;
}

/**
 * Optional interface for steps of type 'llm_call'.
 * Extends Step with a strongly typed payload.
 */
interface LLMCallStep extends Step {
  type: 'llm_call';
  payload: ModelCall;
}

/**
 * Optional interface for steps of type 'tool_call'.
 * Extends Step with a strongly typed payload.
 */
interface ToolCallStep extends Step {
  type: 'tool_call';
  payload: ToolCall;
}

/** A single user-intent task within a session. */
interface Turn {
  turnId: ID;
  sessionId: ID;
  index: number;
  goal: string;
  trigger: 'user' | 'agent' | 'tool_result';
  steps: Step[];
  cost: CostSummary;
  tokens: TokenUsage;
  status: Status;
  startTime: Timestamp;
  endTime?: Timestamp;
}

/** A complete interaction with the user. */
interface Session {
  sessionId: ID;
  startTime: Timestamp;
  endTime?: Timestamp;
  status: Status;
  turns: Turn[];
  totalCost: CostSummary;
  totalTokens: TokenUsage;
}

// =============================================================================
// Cost Estimation
// =============================================================================

/** Estimated cost for a single turn. */
interface TurnCostEstimate {
  turnIndex: number;
  modelCalls: number;
  toolCalls: number;
  avgInputTokensPerCall: number;
  avgOutputTokensPerCall: number;
  cost: CostSummary;
}

/** Overall cost estimate for a planned session. */
interface CostEstimate {
  expectedTotalCost: number;
  minTotalCost: number;
  maxTotalCost: number;
  currency: Currency;
  breakdown: {
    turns: number;
    averageStepsPerTurn: number;
    modelCalls: number;
    toolCalls: number;
    averageInputTokensPerCall: number;
    averageOutputTokensPerCall: number;
    perTurn: TurnCostEstimate[];
  };
  confidence: 'low' | 'medium' | 'high';
}

// =============================================================================
// Provider Interface
// =============================================================================

/**
 * Contract that every provider implementation must satisfy.
 * Using an interface (instead of an abstract class) ensures maximum flexibility:
 * implementations do not need to inherit from a specific base class,
 * and can be composed with other interfaces as needed.
 */
interface Provider {
  /** Returns the capabilities of this provider instance. */
  getCapabilities(): ProviderCapabilities;

  /**
   * Executes a standardized request and returns an async iterable of provider events.
   * The implementation handles network I/O, retries, and parsing into standard events.
   */
  execute(request: StandardRequest): AsyncIterable<ProviderEvent>;
}
```

---

## 十、下一步计划

- 实现 Token 计数器（本地 tokenizer 映射）和成本计算器。
- 实现 Session/Turn/Step 管理与事件上报，支持自定义 Step 类型。
- 集成 Provider 接口，完成端到端 Demo。
- 逐步引入成本预估模型与质量量化指标。

---

*本文档定义了核心数据模型与契约，重点解决成本追踪的细粒度与可观测性需求，并为执行单元提供了通用扩展能力。*
