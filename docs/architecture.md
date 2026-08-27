# Agent One 架构设计规范

**版本**：2.0
**状态**：与代码同步（本文件描述的每一项都能在代码中找到对应实现；"后续"标注的除外）
**日期**：2026-08-14

---

## 思考

第一性原理公理：

智能即概率：LLM 输出是概率分布，目标是将信息熵降为决策所需的确定性。
结构是信息的载体：机器操作需要强结构，LLM 需要线性文本。
状态是时间的函数：Session 的本质是状态的演进，而非消息的堆积。
基于此，我会这样设计：

核心变更点

1. 从“消息管线”转向“状态机同步”
   抛弃单一 Message 流。
   核心数据结构：AgentState（结构化的 JSON/Protobuf 对象）。包含：current_goal（当前目标）、env_context（环境快照）、working_memory（变量表）、plan_steps（结构化计划）。
   LLM 的角色：LLM 不直接“回复消息”，而是作为 StateTransitionFunction（状态转移函数）。输入 CurrentState + UserInput，输出 DeltaState（状态变更）或 Action（导致状态变更的副作用）。
   优势：
   强结构约束，减少幻觉。
   天然支持断点续传和 Debug（State 是可读的、Diff 是可视化的）。
   消除了 Message 格式转换的繁琐。
2. 重构 Provider 层：双向协议适配
   定义：Provider 不再只是 ask(Message) -> Message。
   新契约：Provider 必须声明其 Modality（模态能力）。
   Native Structured Mode：如果 Provider 支持 Function Calling，直接传输 Schema 和 Structured Object，不转成 JSON String。
   Native Thinking Mode：支持流式回传 reasoning_content（如 DeepSeek-R1, o1），Runtime 将其视为“思维过程流”，不纳入上下文窗口计算，但用于生成 Trace。
   Text Mode：兜底模式。
   Runtime 职责：根据 Provider 的能力声明，动态选择传输协议。不再是“所有转成 Message”，而是“能传对象就传对象”。
3. 上下文策略的极简主义：RAG 优先，全量兜底
   假设：上下文窗口足够大（1M+ token）。
   策略：
   Kernel Strategy：永远保留 AgentState 的全量快照（通常几 KB）。
   Memory Strategy：不再是简单的 append。Memory 是一个 View。
   设计：Context = SystemPrompt + CurrentState(Snapshot) + RetrievedDocs + RecentMessages(仅最近 N 条，作为短期记忆缓冲)。
   去除复杂的压缩：如果超过窗口，直接报错或触发高优先级的“归档决策”Agent，而不是悄悄丢数据。
4. 能力即“副作用执行器”
   重新定义 Invocation：
   Input = AgentState 的只读视图 + Parameters。
   Output = StateDelta（直接修改状态）或 Observation（作为新事件插入历史）。
   区分两类工具：
   Pure Functions（如 calculate、search_web）：幂等，无副作用，返回 Observation。
   State Mutators（如 bash、write_file、sub_agent）：允许写入 Workspace 或修改 State。Runtime 必须为其提供 Transaction（事务） 语义（要么全成功，要么回滚状态，虽然文件回滚很难，但状态层面必须一致）。
5. 引擎的消亡：回归 Loop
   取消 AgentEngine 接口。
   只有 AgentLoop。
   Loop 只做三件事：
   Sync：等待外部输入（User Msg / Tool Result）。
   Decide：调用 LLM (State Transition Function)。
   Act：解析 LLM 输出，若是 Tool Call 则执行并回到 1；若是 Answer 则输出。
   范式在哪？范式在 Prompt Template 和 Output Schema 里。
   想要 ReAct？Output Schema 包含 thought: string, action: string。
   想要 Plan-Execute？Output Schema 包含 plan: array<step></step>。
   Runtime 不关心你是 ReAct 还是 Plan，它只关心 Schema 是否匹配。这真正实现了“策略活”。



## 1. 设计原则

1. **Agent 是一等公民，但定义与实例分离**。Agent 的**定义**（spec + 能力面 + 长期记忆）是可移植、可序列化的数据体；**实例**（上下文、引擎状态、生命周期）是瞬态执行单元。一等公民意味着可寻址、可移植、自包含，不是"一个对象装下所有东西"。
2. **范式可动态更新，type-state 管内部**。推理范式（ReAct / PreThink-Plan-Execute / …）是满足 `AgentEngine` 接口的插件，运行时可在范式之间切换；type-state（判别联合 + 映射类型）约束的是**范式内部**的状态流转（每个 phase 只暴露允许的操作），切换发生在 harness 层，两者互不干扰。交接状态（`AgentState.data`）需按 schema 解释（当前为开放结构，schema 化列为后续）。
3. **core 只定义接口与数据契约，agent 层实现**。core 零外部依赖、不导入任何 SDK；除接口外，core 同时定义**数据契约**（Message / Envelope / AgentOutput / State / Capability），防止各实现悄悄分叉。会话编排、工作空间、治理属于运行时（harness），不进 core。
4. **本地与分布式语义一致 = 契约一致，实现自由**。同一个 `Envelope` 与投递语义声明（幂等键、按 `(from,to,seq)` 有序、at-least-once、超时）是契约；本地内存 bus 是参考实现，分布式 transport 是实现同一契约的另一实现——与 Provider Adapter 同构。对外契约是消息进/消息出（envelope），同步调用只是本地快路径。
5. **能力统一契约 + 插件注册 + 单入口执行**。统一的是**调用边界**（声明、签名、结果形状、横切面），不是**执行方式**（bash 走 spawn、MCP 走协议、HTTP 走 fetch，差异留在各自 invoke 内部）。注册表 `invoke` 是唯一受保护执行入口，任何能力无法绕过横切面（见第 5 章）。

## 2. 分层与依赖方向

```
应用层（CLI / UI）       只依赖运行时接口
运行时（Harness）        生命周期编排、预算执行、workspace 解析、事件分发
核心契约（core）         接口 + 数据契约，零依赖
实现层（agent / providers） 引擎、上下文、记忆、能力、Provider 适配
```

依赖方向：应用 → 运行时 → 核心契约 ← 实现。实现依赖契约，契约不依赖实现。

## 3. 核心概念

| 概念                         | 定义                                                                        | 边界                                       |
| ---------------------------- | --------------------------------------------------------------------------- | ------------------------------------------ |
| **Agent**              | 定义：spec + 能力面 + 长期记忆                                              | 可移植数据体                               |
| **Session**            | 实例：上下文 + 引擎状态 + Provider 绑定                                     | 执行单元，恢复单元（恢复协议为后续）       |
| **Runtime（Harness）** | 执行 Session 的运行时：submit / run / updateProvider / updateEngine / clone | 无状态，可重建                             |
| **Workspace**          | Session 的文件作用域：`{ cwd, writableRoots }`                            | 运行时解析后注入 InvokeContext，能力不自决 |
| **Capability**         | 统一能力：声明（schema）+ 执行（invoke）                                    | 见第 5 章                                  |

## 4. 数据契约

### 4.1 Message（单一消息货币）

Agent、引擎、上下文、Provider 请求全部流通同一种 `AgentMessage`：`role` + 内容片段（text / image / audio / video / file / tool-call / tool-result）。厂商格式差异只在 Provider Adapter 收敛；`metadata` 承载厂商私有数据（如 DeepSeek `reasoning_content`）跨轮回传。

统一的是**载荷**，不是**交互模式**。模式（request/reply、event、stream、pub/sub）是独立维度，由 Envelope 承载（当前实现仅有 send/subscribe，模式维度为后续）。

### 4.2 Envelope 与投递语义（声明）

`Envelope = { id, from?, to?, message, timestamp }`；投递语义声明：at-least-once + 幂等键去重、按 `(from,to,seq)` 有序、调用方不依赖"同步返回"这一实现事实。本地实现为同步扇出的参考实现；`pattern / idempotencyKey / traceId` 字段与分布式 transport 为后续。

## 5. 动作契约：Capability（核心）

### 5.1 为什么是"统一接口 + 插件模式"，而不是二选一

| 方案                          | 后果                                                   |
| ----------------------------- | ------------------------------------------------------ |
| 只要统一接口，不要插件        | 每个能力一套接口，超时/重试/审批/trace 横切面复制 N 份 |
| 只要插件，不要统一接口        | 执行器里`switch(kind)` 爆炸，加一个能力改一次引擎    |
| 统一接口 + 插件注册（本设计） | 横切面集中在单入口；能力差异留在各自 invoke 内部       |

要拒绝的只有**统一执行**：bash 本质是 spawn、MCP 本质是协议、HTTP 本质是 fetch，这些永远不该统一。

### 5.2 契约（core，极简）

```ts
interface Capability {
    name: string;
    description: string;
    inputSchema?: JsonSchema;   // 一物两用：模型工具声明 + 执行前校验
    outputSchema?: JsonSchema;
    kind: "tool" | "mcp" | "http" | "skill";  // 仅元数据，引擎永不 switch
    metadata?: { cost?; latencyMs?; reliability? };
    invoke(input: unknown, ctx: InvokeContext): Awaitable<InvokeResult>;
}

interface InvokeContext {
    sessionId?; signal?; log?; traceId?;
    workspace?: Workspace;        // { cwd, writableRoots }，运行时注入
    allowedTools?: string[];      // 执行期白名单（spec.tools）
    approve?: (name, input) => Awaitable<boolean>;
    timeoutMs?: number;
}

interface InvokeResult { output: unknown; isError?: boolean; durationMs?: number; }
```

关键点：

1. **`inputSchema` 一物两用**——模型看到的工具声明与执行前校验是同一个对象（`toSchemas` 派生 `ToolSchema`，无第二套注册模型）。
2. **`kind` 只是标签**——bash/mcp/http 差异走各自 invoke 内部（adapter），引擎路径只有一条。
3. **skill = 递归**——一个 invoke 内部驱动子 AgentEngine 的 Capability，调用方无感，嵌套能力零新增代码。
4. **结果保持 typed**——`output: unknown` + 各自 `outputSchema`；序列化成字符串是模型面（adapter）的事，能力面不统一成字符串。
5. **能力不自决环境**——cwd、可写根、signal、traceId 由运行时注入；能力缺失环境时**拒绝而非猜测**（bash 无 workspace 时拒绝执行，绝不回退宿主进程 cwd）。

### 5.3 单入口：`CapabilityRegistry.invoke`

注册表 = 注册 + 模型可见视图 + **唯一受保护执行入口**：

```
invoke(name, input, ctx):
    1. 查注册表（不存在 → isError）
    2. 白名单（ctx.allowedTools，执行期二次校验；视图层过滤不构成安全边界）
    3. inputSchema 校验（迷你 JSON Schema 子集：object/string/number/integer/boolean/array）
    4. 审批钩子（ctx.approve，拒绝 → isError，能力本体不执行）
    5. 超时（ctx.timeoutMs）
    6. capability.invoke(input, ctx)
```

任何横切面只能在这里实施，能力实现无法绕过。引擎层（`executeToolCalls`）只负责事件发射（tool-call / tool-result）与 `ToolResult` 包装（`callId` 归属消息面）。

## 6. 信任边界

- **模型输出不可信**：执行期白名单 + inputSchema 校验在单入口强制（已实现）；视图层白名单只是可见性过滤。
- **工具输出不可信**：`isError` 标记回流，作为不可信输入进入上下文（已实现）。
- **环境隔离**：bash 等能力只运行在注入的 `workspace.cwd` 内；无 workspace 即拒绝（已实现）。路径越界拦截（`..` / 绝对路径 / 符号链接逃逸）与沙箱强隔离为后续。
- **审批**：`approveTool` 钩子由宿主配置，能力调用前经单入口强制生效。

## 7. Provider 栈

四层，各司其职；引擎只依赖 `LLMProvider` 契约，client / bridge 对引擎完全透明：

```
核心 / 引擎 → LLMProvider（唯一契约：ask / askStream / models / defaultModel）
  → Client（@agent-one/provider-client，观察者层）
      日志 / 事件 / 监测 + 重试 / 超时 / 错误映射；
      实现同一 LLMProvider 契约，提供 stats 指标；不碰业务状态
  → Bridge（@agent-one/adapter-pi-ai，唯一转换点）
      pi-ai ↔ LLMProvider 契约：AgentMessage[] ↔ pi Context（含 JSON Schema → TypeBox）、
      pi 流式事件 → LLMStreamChunk（thinking_delta→reasoningDelta、toolcall_*→toolCallDelta）、
      pi usage → LLMUsage、pi 错误 → ProviderError；无任何横切面
  → pi-ai（@earendil-works/pi-ai，第三方）
      协议实现 + 厂商目录（OpenAI / Anthropic / DeepSeek / Gemini …），
      厂商知识（模型表 / thinking 参数 / reasoning_content 回放要求）全部内置
  → Provider（@agent-one/provider-deepseek，厂商具体化 + 组装）
      只做组装：选 pi-ai 的 DeepSeek provider → bridge → client，
      对外唯一入口 createDeepSeekClient()，日志 / 事件 / 监测 / 重试 / 超时一次就位
```

- **client 是"上一层"**：`createProviderClient({ provider, maxRetries, timeoutMs, logger, onEvent })` 包装任意 LLMProvider；事件（request / stream-delta / response / retry / error）+ 监测（`stats`：requestCount / retryCount / errorCount / totalTokens / totalDurationMs）都在这层；组装发生在 wiring 层，谁用谁包。
- **协议映射外包给 pi-ai**：不再为每家厂商手写 adapter——协议实现、模型目录、厂商特例（DeepSeek `reasoning_content` 回放、Anthropic thinking budget 等）由 pi-ai 维护。系统只有一个 bridge 做契约翻译，厂商"横向扩展"成本归零。
- **每个 provider 只做具体化 + 组装**：`createDeepSeekClient()` = client → bridge → pi-ai(deepseek)。**不暴露裸 provider 函数**（与能力层"单入口"原则一致，避免第二条绕过观测/治理的调用路径）；需要裸 provider 的高级用法直接用 adapter-pi-ai 组装。
- **换库 / 升级 pi-ai** 只影响 bridge 一个文件：引擎与 client 只认 `LLMProvider` 契约。

**Provider 契约设计**（`core/provider.ts`）：内核 = `ask / askStream / models / defaultModel` + 统一错误（`ProviderError`）；扩展 = 可选成员（`listModels?` / `getBalance?`，client 装饰器必须透传）；治理（成本/限流/监测）在 client 层，不进契约；厂商特有采样参数（maxTokens / thinking / response_format / tool_choice）一律经 `request.extra` 透传；chat 契约无 `outputTypes`（输出恒为 text），图像生成是独立接口。能力声明（`ProviderCapabilities`）只用于创建期绑定校验：当前仅 `maxInputTokens` 被消费（上下文窗口上限），`supportsToolCalls / inputTypes / supportsStructuredOutput / maxOutputTokens` 的创建期强制校验为后续——现状是绑定前不做能力校验，不兼容组合延迟到调用期才报错。

## 8. 范式与 type-state

- 范式 = `AgentParadigm` 工厂，产出满足 `AgentEngine`（state / done / next / reset）的引擎；
- `TypeStateEngine` 骨架：范式只提供 `handlers`（phase → 操作）与 `transitions`（phase → 下一 phase）两张表，phase 在编译期限定（判别联合 + 映射类型，近似 Rust enum 穷尽匹配）；
- 引擎只经 `EngineEffects`（view / ask / execute）三个只读端口触达运行时；一切写入经 `AgentOutput` 声明，由运行时统一提交——**全系统唯一写路径**；
- 范式切换（`updateEngine`）在 harness 层：当前状态 data 移交新引擎（按约定解释；schema 化为后续）；
- 预算由外部 Governor（观察者）注入，经 `control.terminate` 收敛，不进内核契约。

## 9. 可观测性与治理

- 事件流（`AgentEvent`）：stream / reasoning / tool-call / tool-result / step / usage / finished / error，观察者订阅（CLI 流式渲染、预算、结果捕获都走它）；观察者异常不阻断执行。
- Provider 观测（client 层）：`ProviderClientEvent`（request / stream-delta / response / retry / error）+ `stats`（requestCount / retryCount / errorCount / totalTokens / totalDurationMs），宿主可订阅事件或定时采样指标。
- 治理（预算 Governor）：外部观察者 + 收敛动作，独立于正确性内核。
- trace（traceId/spanId 贯穿）与持久化 run log：后续。

## 10. 工程约束

- core 零依赖；类型严格（`strict` + `exactOptionalPropertyTypes` + `noUncheckedIndexedAccess`）；
- 全 JSON 可序列化：Message / Envelope / AgentOutput 无闭包、无运行时对象引用；
- 测试：hermetic harness（fake provider），行为测试钉死流转 / 预算 / 审批 / 统计；录制回放为后续；
- 能力接入新类型（MCP / HTTP / skill）= 实现一个 `Capability`，引擎与注册表零改动。

## 11. 现状对照

**已实现**：单一消息货币、引擎-运行时边界（声明式产物 + 统一提交）、Capability 统一契约 + 单入口（白名单 / schema 校验 / 审批 / 超时）、bash 工作目录强制、Provider 四层栈（core 契约 → client 观察者 → pi-ai bridge → pi-ai 协议+厂商目录，provider 包只做具体化+组装，单入口 `createDeepSeekClient`，含 client 事件与 stats 监测）、type-state 双范式、事件流、预算 Governor、per-Session workspace（CLI）。

**后续**（契约已留位）：checkpoint / 事件日志恢复、Envelope 模式维度与分布式 transport、trace 贯穿、上下文压缩自动恢复、Provider 能力创建期强制校验、canonical state schema 化、沙箱强隔离、多 Agent 协作。
