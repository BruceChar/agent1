# Agent 适配器契约

[契约定义](../crates/adapter/src/lib.rs) 以会话和回合为单位。工作台拥有项目、本地会话 ID、历史和运行状态。适配器拥有远端连接、协议原始 ID 和消息转换。

## 添加协议

1. 在 `crates/adapter` 内实现 `Adapter`。用 `descriptor()` 提供稳定且唯一的 ID、界面名称、模型选择能力和权限说明。已存会话按此 ID 选择适配器。
2. 在 `open(OpenSession)` 中使用传入的绝对工作目录。无 `resume` 时创建会话，有值时恢复原会话。若远端不支持恢复，明确返回错误，保留本地历史。工作台为初始化设置 45 秒超时。
3. 返回持有连接的 `Box<dyn AgentSession>`。工作台在首轮发送前保存 `remote_id()`，每轮以独占借用调用 `prompt`。同一连接可以复用，发生错误或归档时丢弃。子进程应随连接关闭。
4. 在 `prompt` 中同时消费上游事件和 `Control` 通道。通过 `Emit` 发出标准事件。正常返回 `Outcome::Completed`，中断返回 `Outcome::Cancelled`，协议和传输错误返回 `Err`。不要把原始协议对象交给 UI。
5. 在 [启动入口](../src/main.rs) 注册实例。注册顺序决定新会话中的默认 Agent。启动参数仅从本地命令行读取，HTTP 请求不能指定可执行程序。
6. 用 [stdio 契约测试](../crates/adapter/tests/protocol.rs) 的方式验证新建、恢复、片段、重复事件、权限、失败和中断。非 stdio 实现也可以直接实现这两个 trait，无需依赖 JSON-RPC。

## 原生入口

桌面和 Web 都通过同一个 Workbench 调度。旧适配器可继续实现 `open` 和 `prompt`。新增的 `open_configured` 在适配器没有声明只读能力时拒绝只读请求，`prompt_with_images` 默认拒绝非空图片列表。Codex 实现两项扩展，文本和 `localImage` 分别进入 `turn/start`。

Codex 和 ACP 可保持长连接并使用远端会话 ID 恢复。[短连接适配器](../src/engines.rs) 每轮从 SQLite 读取最近 16 条用户和助手消息，不回放工具审批。引擎和 Bot 选择绑定到会话，Bot 指令与已启用技能按每次提交时的配置加载。

## 事件与一致性

| 契约 | 语义 |
| --- | --- |
| `Text { item, text, replace }` | 同一回合内按 item 累加；最终快照用 replace 覆盖，防止增量与最终回复重复 |
| `Activity { item, title, detail, status }` | 同一工具调用更新同一条记录，空字段保留现值。历史中工具详情最多保留 32,000 个字符 |
| `Permission { request, title, detail, can_allow }` | 每次请求使用独立本地 ID。没有按次授权选项时只能拒绝 |
| `Control::Decide` | 工作台核对会话、待处理状态和可选动作，适配器把本地 ID 映射回对应的协议请求并消费一次 |
| `Control::Cancel` | 取消当前回合，关闭前等待远端确认。内置 stdio 适配器超时 8 秒后丢弃连接 |

消息键包含本地回合 ID，可防止不同回合重复使用原始 item ID 导致历史覆盖。应用重启或回合结束会将未处理的审批标为过期。持久化历史用于显示，后续上下文由远端会话恢复，加载回放不会重复写入本地。

## 提供商、模型和权限

`Adapter::models(cwd, provider)` 按工作目录和可选提供商读取模型目录。Codex 通过 `model/list` 分页获取可见模型和推理档位，通过 `config/read` 和 `modelProvider/list` 读取默认值和提供商名称。无法获取提供商列表时仍可用已有模型目录。明确切换到其他提供商时，不沿用原提供商的默认模型或推理档位。

默认提供商为 OpenAI 且当前选择仍为该提供商时，可通过 `account/read` 查询是否明确缺少登录，设置 `refreshToken=false`。只保留是否需要登录的布尔值。旧版 CLI 不支持、响应不完整或超时均视为未知，不阻止发送。此检查不验证远端推理可用性。

`OpenSession.provider` 对应 Codex 新建或恢复请求的 `modelProvider`。未选择时保留 CLI 默认行为。切换提供商后丢弃旧的空闲连接，在下一轮恢复会话。模型与推理档位由 `turn/start` 传递。

桌面端的 `submit_composed` 在工作台内处理本轮指令和系统选择器返回的路径。浏览器和定时任务使用不解析指令的提交入口。计划或审查需要收紧权限时，启动独立只读连接，用后丢弃。适配器仅接收解析后的输入和权限。

## 内置映射

### Codex App Server v2

遵循 [Codex App Server 手册](https://developers.openai.com/codex/app-server/)，以已安装的官方 CLI 为服务端。每条活动连接由工作台启动一个 `codex app-server --listen stdio://` 子进程。工作台不开放监听端口。Codex 采用省略 `jsonrpc` 版本字段的 JSONL，ACP v1 单独保留标准 JSON-RPC 2.0 信封。

独立入口 `agent-one --app-server [项目路径]` 让本地客户端直接对接同一官方服务端。标准输入输出专用于协议，错误写入标准错误。此入口不启动 GPUI、Web、数据库或其他适配器，不读取工作台配置。调用端自行负责握手、沙箱和审批，应只向受信任的本地客户端提供此通道。桌面和 Web 则始终经过工作台适配器。

| 模块 | 责任 |
| --- | --- |
| `rpc.rs` | 管道、分帧、请求 ID、限时取消、临时审批映射。只对匹配到的响应解释 RPC 错误 |
| `app_server.rs` 与 `app_server/` | 连接与握手、模型和配置查询、线程、回合关联、服务端请求、终态。使用稳定接口，不开启实验特性 |
| `codex.rs` 与 `codex/` | 实现工作台 Adapter 和 AgentSession，转换模型目录、文本、工具进度、审批和结果。ACP 独立实现，不转译成 Codex |

使用 `turn/start` 响应中的 ID 绑定当前回合。响应前的通知限量排队，响应后只消费当前线程和回合的消息。迟到的旧回合通知及 RPC 响应不能覆盖新回合。停止时等待回合 ID，再发送一次 `turn/interrupt`。可重试错误等待服务端继续处理，最终结果以 `turn/completed` 为准。

只读连接拒绝写入审批，恢复时校验远端线程 ID 和返回的沙箱。按服务端可选动作展示一次性授权，不扩大为会话或持久规则。服务端主动撤销审批时同步撤下工作台按钮。额外权限请求返回空授权，不自动回答需要人工输入的请求。工具输出按 item 追加并限制在 32,000 字符，结束快照覆盖增量。变更摘要不保存整份补丁。

使用临时目录和独立的 `CODEX_HOME` 做真实 CLI 验证。使用 `fixtures/codex.rs` 在两个平台复现跨回合乱序、审批撤销、工具增量和中断，不向在线模型发请求。

### 协议对照

| 操作 | Codex app-server v2 | ACP v1 |
| --- | --- | --- |
| 初始化 | initialize、initialized | initialize 和能力协商 |
| 新建与恢复 | thread/start、thread/resume | session/new、session/load |
| 提交 | turn/start | session/prompt |
| 消息 | item/agentMessage/delta、item/completed | session/update 的 agent_message_chunk |
| 工具与计划 | item/started、item/completed、item/commandExecution/outputDelta、item/plan/delta、turn/plan/updated、turn/diff/updated | tool_call、tool_call_update |
| 审批 | 命令和文件变更的 requestApproval、serverRequest/resolved | session/request_permission |
| 中断 | turn/interrupt | session/cancel |
| 结束 | turn/completed | prompt 结果中的 stopReason |

传输层使用换行分隔的 JSON，单帧最大 16 MiB。Codex 和 ACP 各自处理握手、消息过滤、错误和终止条件。未知服务端请求返回方法不受支持。可用 `codex app-server generate-json-schema --out target/schema` 对照当前安装版本的协议定义。
