
Agent Harness Framework (AHF) 设计文档
--------------------------------------

## 1. 概述

Agent Harness Framework (AHF) 是一套为非确定性大语言模型（LLM）提供确定性边界、状态管理和副作用隔离的控制论系统。框架以**状态机为第一公民**，通过严格分层与插件化策略，实现 Agent 的可观测、可迭代与安全可控。

## 2. 核心设计原则

1. **状态优先**：以图/状态机模式驱动，Agent 仅作为状态机中的决策节点，剥夺 Agent 的控制流控制权。
2. **外置化状态**：运行态完全序列化外置，LLM 调用无状态化，支持任意节点的崩溃恢复与重放。
3. **可观测与反哺闭环**：全链路遥测，Token消耗、上下文密度等指标不仅用于监控，更作为后续策略调优的输入。
4. **策略可插拔与最小变更**：执行引擎固定，认知策略（如文档先行、AST最小Diff生成）以插件形式动态挂载。
5. **统一能力与安全防线**：所有外部交互通过统一的 Capability `invoke` 执行，强制实施基于范围的权限校验。
6. **确定性验证闭环**：Agent 输出必须经过确定性 Evaluator 验证，方可推进状态机。

---

## 3. 架构图

### 3.1 Mermaid 架构图

```mermaid
graph TD
    subgraph "Observability Plane (观测层 - 横切关注点)"
        OT[Telemetry Pipeline]
        OT -->|Metrics/Traces| OM[Analytics & Feedback]
    end
    subgraph "Control Plane (控制层 - OS Kernel)"
        SM[State Machine & Graph Engine]
        CK[Checkpoint Manager]
        SM --> CK
    end
    subgraph "Cognitive Plane (认知层 - Thinker)"
        PE[Prompt & Context Engine]
        SP[Strategy Plugins - 策略插件]
        LLMAdapt[LLM Adapter / Provider Gateway]
        PE --> SP
        SP --> LLMAdapt
    end
    subgraph "Capability Plane (能力层 - I/O & Syscalls)"
        Sec[Security & Capability Guard]
        TR[Tool Registry]
        SB[Sandbox Executor]
        Sec --> TR --> SB
    end
    %% Cross-Plane Interactions
    SM -->|1. Node Trigger & State| PE
    PE -->|2. Intent/Action Request| Sec
    Sec -->|3. Execution Result| SM
    LLMAdapt -->|4. LLM API Calls| External_LLM[External LLM Providers]
  
    %% Observability Hooks
    SM -.->|Hooks| OT
    PE -.->|Hooks| OT
    Sec -.->|Hooks| OT
    SB -.->|Hooks| OT
    OM -.->|Feedback Loop| PE
```

### 3.2 文本版架构图

```text
=======================================================================
                    [ Observability Plane (观测层) ]
                  (Telemetry Pipeline -> Analytics & Feedback)
=======================================================================
      ↑               ↑               ↑               ↑
      | (Hooks)       | (Hooks)       | (Hooks)       | (Hooks)
      |               |               |               |
[Control Plane] --1.Trigger--> [Cognitive Plane]      |
  (State Machine)                (Prompt Engine)      |
      |                               |               |
      |                               +-- LLM Adapter ---[ External LLM ]
      |                               |               |
      |                       [Strategy Plugins]      |
      |                               |               |
      +<-- 3. Result -----------------+               |
      |                                               |
      +--- 2. invoke (Intent) ----> [Capability Plane]
                                        (Security Guard)
                                              |
                                        [Tool Registry]
                                              |
                                        [Sandbox Exec]
=======================================================================
```

---

## 4. 核心分层设计

### 4.1 Control Plane (控制层) - 确定性边界

控制层是框架的内核，不包含任何 LLM 调用，保证绝对的确定性。

* **State Machine (状态机引擎)**：基于图结构定义任务流转。节点类型包括：
  * `DecisionNode`: 接收 LLM 意图，决定下一个路由。
  * `ActionNode`: 执行特定工具调用。
  * `EvalNode`: 执行确定性验证（如 AST 解析、单测运行）。
* **State Object (状态对象)**：全局唯一的上下文载体，包含 `task_goal`, `history`, `scratchpad`, `current_artifact` (如当前代码文件状态)。
* **Checkpoint Manager (存档管理器)**：在每次状态流转前，将 State Object 序列化持久化。若发生异常或死循环，可回滚至上一安全状态。

### 4.2 Cognitive Plane (认知层) - 受约束的推理

负责与 LLM 交互，是 Provider 适配的所在地。

* **Prompt & Context Engine (上下文引擎)**：负责组装 Prompt。根据当前 State 和策略，拉取记忆库、模板库，计算 Token 占用，必要时触发压缩。
* **Strategy Plugins (策略插件)**：核心可插拔模块。例如前端代码生成策略，强制约束 LLM 必须基于 AST Diff 输出，而非全量生成。
* **LLM Adapter (Provider 网关)**：
  * **向下**：对接各 LLM Provider (OpenAI, Anthropic, 智谱 GLM 等)。
  * **向上**：提供统一接口 `chat(messages, tools, params)`。
  * **职责**：API 协议转换、流式 SSE 解析、统一 Token 计算器、重试与限流控制。

### 4.3 Capability Plane (能力层) - 安全与执行

系统的“手脚”，管理所有外部副作用。

* **Security Guard (安全守卫)**：拦截所有 `invoke` 请求。基于 Capability 语义校验：当前 Agent 节点是否有权限调用此工具？参数是否越界（如越权读写文件）？
* **Tool Registry (工具注册中心)**：动态注册和发现工具。工具定义包含严格的 JSON Schema 入参定义。
* **Sandbox Executor (沙箱执行器)**：在隔离环境（如 Docker/WebAssembly）中执行代码、运行测试、读写受限文件系统。

### 4.4 Observability Plane (观测层) - 数据反哺

不参与业务流转，通过事件总线监听全系统。

* **Telemetry Pipeline (遥测管道)**：收集结构化 Span。记录每个节点的耗时、LLM 调用的 Token 消耗（分 System/User/Output 计）、上下文命中率。
* **Feedback Loop (反哺机制)**：分析上下文效率（如：生成的代码有多少行被有效采纳？检索的记忆是否被 LLM 引用？）。分析结果异步写入策略配置中心，指导下一轮 Prompt 策略的自动调优。

---

## 5. 核心数据结构与接口定义

### 5.1 统一状态定义

```typescript
interface AgentState {
  task_id: string;
  goal: string;
  // 状态机当前节点
  current_node: string; 
  // 外置化记忆与历史
  messages: Message[]; 
  // 工作产物（如代码文件的 AST 或文本）
  artifacts: Record<string, Artifact>; 
  // 遥测指标快照
  telemetry_snapshot: {
    total_tokens: number;
    context_efficiency: float;
  };
}
```

### 5.2 Capability 统一调用接口

```typescript
interface CapabilityInvokeRequest {
  // 调用者身份（由 Control Plane 签发）
  agent_node_id: string; 
  // 请求的能力签名，如 "fs.read_file"
  capability: string; 
  // 能力参数
  parameters: Record<string, any>; 
  // 请求的范围限制（安全层强制校验）
  scope: {
    allowed_paths?: string[];
    max_timeout_ms?: number;
  };
}
interface Capability {
  name: string;
  schema: JSONSchema; // 入参强校验
  execute(req: CapabilityInvokeRequest): Promise<ExecutionResult>;
}
```

### 5.3 LLM Provider 适配接口

```typescript
interface LLMProvider {
  // 统一对话接口
  chat(req: ChatRequest): AsyncGenerator<ChatChunk>;
  // 统一 Token 计算（用于上下文引擎预处理）
  count_tokens(messages: Message[]): number;
}
```

---

## 6. 典型工作流：前端代码修复任务

以“修复一个 React 组件的样式问题”为例，展示四层协作：

1. **Control**: 初始化状态机，进入 `ANALYZE_TEMPLATE` 节点。触发 Cognitive Plane。
2. **Cognitive**: Context Engine 拉取目标组件 AST，加载“最小变更策略”插件，组装 Prompt。通过 LLM Adapter 调用 GLM-4。
3. **Cognitive**: LLM 返回意图，需要读取基础样式库。Cognitive 将意图发回 Control。
4. **Control**: 解析意图，流转到 `FETCH_DEPS` 节点。向 Capability Plane 发起 `invoke('fs.read', {path: 'base.css'})`。
5. **Capability**: Security Guard 校验路径安全，Sandbox 读取文件，返回内容更新至 Control 的 State 中。
6. **Control**: 流转到 `CODING` 节点。
7. **Cognitive**: 基于新的 State（包含 base.css），结合“最小变更策略”，生成 AST Diff，而非全量代码。
8. **Control**: 流转到 `EVAL` 节点。触发 Capability 执行 `npm test`。
9. **Capability**: 沙箱运行测试，返回 Fail/Pass。
10. **Observability**: 全程监控到此次循环消耗了 5000 Tokens，其中 80% 是有效代码 Diff，记录反哺系统。

---

## 7. 扩展机制

* **接入新的大模型**：仅需在 Cognitive Plane 的 `LLM Adapter` 层实现 `LLMProvider` 接口，无需修改 Control 和 Capability 层代码。
* **添加新的工具**：在 Capability Plane 的 `Tool Registry` 注册新的 `Capability` 对象及 JSON Schema，由安全层自动纳入管控。
* **更换执行策略**：实现新的 `Strategy Plugin` 并注入 Cognitive Plane 的 Context Engine，即可改变 Agent 的行为模式（如从“从0生成”切换为“模板驱动迭代”）。
