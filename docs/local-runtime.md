# 本地工作区与 Agent 调度

## 原生窗口与任务进程

原生启动器独占数据目录，持有 Workbench、引擎连接、审批和调度。窗口是独立的子进程，通过继承的匿名管道交换带请求编号的消息，桌面界面无需监听端口。断开窗口不撤销已受理的操作。再次启动只向同目录的运行实例发出唤醒信号。窗口重建时从同一运行时读取最近会话及目标状态，之后按版本号继续刷新，禁止重放历史请求。

关闭最后一个窗口时，已派发的任务继续执行。工具审批和任务确认（包括首次工作树写入授权）都会保留原请求，即使暂时没有成员在执行。无活动工作后运行时退出。用户停止目标、后台进程被结束、关机和注销不属于断开窗口。后台异常退出后沿用原有中断保护，禁止自动重派。

已启动的定时任务保存请求回执，下一次打开窗口时按回执核对结果，保留原派发时间。尚未到点的定时任务仍按原规则在原生窗口打开时检查。

团队的独立工作树可打开后台 PTY。后台根据成员会话查验已获准的工作树，拒绝外部路径和原项目。打开、读快照、输入单行命令和停止分别由 `pty.open`、`pty.read`、`pty.write`、`pty.stop` 处理。关闭面板或断开窗口仅取消查看。终端输出尾部在进程内保留，重新打开同一个终端可以接续。禁止将终端输出转发给模型或把模型文字当作命令执行。对话与工具的结构化记录仍走 Codex app-server，由后台保存到 SQLite。

目标是把 Orca 的本地会话调度逻辑移植到 Agent One 的 Rust 核心。普通目录与独立 Git 工作树都是有稳定项目 ID 的工作区。一个本地会话绑定工作区、适配器和独立的远端上下文。现有桌面、定时任务和 Web 复用 Workbench、SQLite 与适配器，不依赖 Orca 进程。

## 上游与取舍

依据 [Orca 1.4.320](https://github.com/stablyai/orca/tree/c8fecc7869c364120d9b0c0b45bdf128e4a5a538) 的 [回执](https://github.com/stablyai/orca/blob/c8fecc7869c364120d9b0c0b45bdf128e4a5a538/src/shared/agent-conversations/agent-send-receipt-schema.ts)、[发送](https://github.com/stablyai/orca/blob/c8fecc7869c364120d9b0c0b45bdf128e4a5a538/src/main/runtime/agent-conversations/agent-conversation-send.ts) 和 [等待判定](https://github.com/stablyai/orca/blob/c8fecc7869c364120d9b0c0b45bdf128e4a5a538/src/main/runtime/agent-conversations/agent-conversation-wait-verdict.ts) 移植。许可证见 [第三方声明](../THIRD_PARTY_NOTICES.md)。

- 一个请求只对应一个回合。用本地会话 ID、请求 ID 和原文校验重试，独立数据库和 Web 启动令牌限定本机调用范围。没有共享回合或中途改写。不同会话并行，同一会话最多一个活动回合，按接收顺序排队。
- 发出回执表示本机已经接收。收到回复片段、其他回合完成或等待超时都不能证明本次成功。等待只检查本次记录，审批未决时交还控制权。按会话和请求双重定位，结果包含本次回复和产物。
- 只有实际开跑时才写入用户消息和读取历史。一次授权只适用于当前会话中仍待处理的请求。停止与撤销按任务 ID 路由，不能误停下一条。成功后才推进队列，失败、取消、异常退出后暂停。重启清理旧审批并标记中断，不自动重放有副作用的工作。恢复时重新校验当前权限和技能。
- 单个会话最多排队 16 条文字任务。附件需在空闲时发送，避免将项目外路径或过期的文件授权带入队列。排队期间不得归档或切换模型。

## 调用与验收

通过现有受保护的 Web 接口或原生客户端操作。无需新增监听服务。使用临时数据库、两个工作目录和可控适配器验证并行、忙时排队、幂等重试、越权拒绝、等待超时、确认后继续、取消、失败和重启。验证以前的会话记录仍能打开。

### 接口约定

所有路径都在 `/api` 下，沿用 `--web` 的本机地址、Host 和启动口令校验。每次启动的口令通过 `X-Agent-One` 传递。桌面应用直接调用 Rust 方法，不启动 HTTP 服务。

1. `POST /projects` 提交本地绝对路径 `path`。需要隔离写入时，给 `POST /projects/{project}/worktrees` 传入新分支名 `branch`，使用返回的独立项目 ID。目录中的未提交文件只留在原处。
2. `POST /sessions` 接收 `project`、`adapter`、可选的 `model` 和 `session_id`。客户端可提供小写 UUID v4 以便丢失回执后重试。仅在该会话仍可用且项目、适配器、模型和会话类型一致时返回原 ID。会话在收到第一条任务时才启动 Agent。
3. `POST /sessions/{session}/prompt` 接收 `text` 与可选的 `request_id`（小写 UUID v4）。建议每条任务生成一次，重试时复用。成功返回 `ok`、`session`、`request_id` 和原始 `delivery`，立即提交为 `admitted_submitted`，排队为 `admitted_queued`。已接收的任务沿用原回执，变更会话或原文会报错。
4. `GET /sessions/{session}/requests/{request_id}` 返回 `state`、原文、回答、产物路径、错误及待处理审批。加上 `/wait?timeout_ms=15000` 等待该条结果，最长 30 秒。返回的 `status` 见下表。流式内容可能只是部分结果。多个 Agent 可同时等待各自的 ID。
5. `POST /sessions/{session}/control` 通过 `action` 和 `request_id` 定位操作。用 `cancel` 请求停止当前回合，`remove` 移除一条排队任务，`resume` 指定暂停队列的队首以继续整个队列。用 `decide` 时还需传 `request`（审批 ID）和布尔值 `allow`，仅在 `can_allow` 为真时可允许。旧调用的取消与审批可以省略任务 ID，此时目标为当前活动回合。新调用应始终传 ID。
6. 重连先读取 `GET /state?session={session}`，查看会话的 `active_request`、`queued` 和选中会话的 `queue`。数据库保存任务原文和会话记录，请保护数据目录，避免输入密钥。旧会话按原记录打开，升级前的历史消息不补造任务回执。

| 等待结果 | 任务状态与下一步 |
| --- | --- |
| `timed_out` | 仍在 `running` 或 `queued`。用相同 ID 继续等待 |
| `needs_approval` | `waiting`。查看本任务的 `approvals`，由用户逐项决定 |
| `done` | 检查 `state`。仅 `completed` 表示成功，另外两种是 `failed` 和 `cancelled` |
| `paused` | 确认工作区和待执行任务后恢复队列，或移除任务 |
| `interrupted` | 进程退出前尚未记录终态。先核对文件及外部影响，再决定是否用新 ID 发起新回合 |

恢复会复用适配器保存的远端会话 ID。能否恢复远端上下文取决于对应引擎。运行时不对中断的工具调用做自动重试。共用一个目录的会话也共用磁盘文件，文件变化检测无法判断写入来源。需要隔离时请用独立工作树。
