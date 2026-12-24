# Agent One

面向 Windows 和 macOS 的本地 Agent 工作台。桌面端用 Rust 和 GPUI 实现，直接调用原有的 Workbench、SQLite 和 Agent 适配器。默认引擎为 Codex。浏览器入口可通过 `--web` 单独启动。

## 直接使用

在原生 Codex 新会话输入目标就能启动[自动协作](docs/teams.md)。全局管家负责拆解、跟进与汇报，专职助手并行执行。主会话持续显示成员正文、工具进度和审批。可随时补充要求或停止目标。验收和汇总期间会保留草稿。默认只读，写入需单独批准 Git 工作树。

最左侧图标栏提供 Bot、MCP、定时任务、并行任务、技能和设置。可在 Bot 管理修改全局管家的名字和风格、新建专职助手，或编辑管家为当前项目创建的角色。原有首个 Bot 的自定义资料会保留。使用 `@研究助手` 或 `/chat` 直接对话。已交付目标的追问另开关联目标，规划时带入上一份交付摘要。`/team` 始终新建独立目标。

在主会话点“目标看板”分别查看执行进度和验收进度，也可以从“并行任务”打开最近的目标。新的只读验收会话会逐项核对证据。驳回后，系统在剩余预算内自动安排一轮返工和复验。复验仍未通过会停止交付，保留原因和工作记录。

完成后在主会话点[审查改动](docs/team-changes.md)，按成员和文件选择要带回原项目的修改。独立验收依据原项目和成员提交的材料，仍需人工核对工作树差异。确认前可查看合并后的差异，冲突时不会写入。

在本分支可从侧栏打开[并行任务](docs/native-runs.md)。选好本地项目，点击“填入示例”再“开始任务”。两个只读 Codex 会话会分别梳理项目入口和测试风险。查看结果后，点击“确认继续”生成汇总。任务调度运行在 Agent One 的 Rust 进程内，无需安装 Orca。

在 [Desktop 工作流](https://github.com/BruceChar/agent1/actions/workflows/desktop.yml) 中选择已通过的 main 构建，在 Artifacts 下下载对应系统的压缩包。Windows 解压后运行 `agent-one.exe`。macOS 解开外层和内层压缩包后打开 `Agent One.app`。Mac 应用包含 Intel 和 Apple Silicon 两种架构，仅本地签名，尚未通过 Apple 公证。

首次打开时选择项目目录。默认引擎使用本机的 Codex CLI 和登录配置。若提示无法启动，在「引擎设置」中用文件选择器指定 Codex 程序。若提示需要登录，在本机完成 Codex 登录后点击「重试」。只读模式仍会把任务与引用发送到选定的引擎，请先核对提供商。

## 从源码启动

安装 Rust stable、Git 和支持 `app-server` 的 Codex CLI。首次使用前请通过本机 Codex 完成登录。Windows 构建建议使用 MSVC 工具链、Visual Studio C++ 生成工具和 Windows SDK。macOS 构建需要 Xcode 和 Metal 编译器。

```sh
codex --version
cargo run --locked -- .
```

- 在 Windows 和 macOS 上，以上命令会在当前目录打开原生工作台。可把 `.` 换成项目路径。Windows 用户可通过 `--codex` 指定 `codex.exe` 的绝对路径。
- 用 `cargo run --locked -- --web .` 启动原有的浏览器客户端，在终端打开打印的本机链接。其他平台默认使用此入口。两种客户端共用数据库，同一数据目录同时只能运行一个实例。
- Windows 可执行 `cargo build --release --locked` 构建 `target/release/agent-one.exe`。macOS 可执行 `bash scripts/package-macos.sh` 生成 `target/release/Agent One.app` 和 `target/Agent-One-macOS.zip`。macOS 本地签名包未做 Apple 公证。
- [Desktop 工作流](.github/workflows/desktop.yml) 在 Windows、macOS 上分别运行工作区测试和 GPUI 测试窗口绘制，随后构建并检查 release 包。Windows 启动真实窗口。macOS 在 Intel 主机通过 `bash scripts/package-macos.sh --universal` 合并两种架构，验证程序包，在有 Metal 设备时启动真实窗口。

## Codex App Server

默认工作台通过独立的 Rust 适配器启动本机 Codex CLI，采用 [App Server v2](https://developers.openai.com/codex/app-server/) 的 stdio 接口。ACP v1 使用独立的 `--acp` 入口。模块和消息映射见[适配器契约](docs/adapters.md)。

## 桌面工作流

1. 点左栏「项目」旁的加号打开目录，也可以在新会话标题下切换项目。点「项目」可改为按最近使用排列。通过「搜索」筛选项目名或会话标题，按 Enter 打开首个结果，按 Esc 退出搜索。拖动侧栏右边缘调整宽度，通过左上角箭头前进或后退。
2. 直接输入任务，或用 `@`、`/`、`$` 添加本轮指令。点输入框左下角的加号打开系统文件选择器，可多选项目内外的文件。也可以在右侧文件面板预览后点「引用」。每轮最多 8 个文件，单个文本上限 64 KiB，文本总计上限 128 KiB。Codex 还可接收 PNG、JPEG 和 WebP，每张上限 12 MiB。选择项目外的文件会将内容交给当前引擎，引用历史只记文件名。
3. 使用 Windows 的 Ctrl + Enter 或 macOS 的 ⌘ + Enter 发送，Enter 换行。不同会话可并行执行。需要审批时，左侧会显示「待审批」，在对应会话中允许本次或拒绝。支持停止、归档、恢复和重启后续聊。
4. 在「变更」中刷新分支和改动，点击文件查看相对 HEAD 的差异。输入新分支名可创建并进入独立工作树。原目录未提交的修改不会带入新工作树。
5. 点击回答下方的文件图标，将回复写入项目的 `outputs/`。右上角的面板按钮可打开文件、变更、产物和引用。「产物」还会列出运行期间检测到的文件变化。检测基于文件大小和修改时间，最多扫描 6,000 个条目、深入 12 层、展示 250 项变更。多个任务共用目录时，变更可能来自其他任务。

生成时可上滚阅读前文，回到底部后继续跟随。结束后自动排版常见 Markdown，包括标题、列表、引用、表格和代码。宽表格与长代码行可横向滚动。「复制代码」只复制该代码块，回复下方的复制和保存保留完整原文。图片、链接和 HTML 只显示文字，超长或结构过于复杂的回复直接显示原文。

最后一轮停止或失败时，点「重新编辑」把原问题放回空输入框。请重新选择需要的附件，确认后再发送。已有草稿和附件会保留。

左下角的「设置」可调整引擎、默认模型和权限。保存会开启新会话，旧会话继续使用自己的引擎和权限。

| 操作 | Windows | macOS |
| --- | --- | --- |
| 新会话 | Ctrl + N | ⌘ + N |
| 搜索项目与会话 | Ctrl + K | ⌘ + K |
| 显示或隐藏侧栏 | Ctrl + B | ⌘ + B |

### 并行任务与恢复

在不同会话里分别发送任务即可并行执行。两项任务都需要修改同一仓库时，先给每项任务创建独立工作树，避免互相覆盖。

普通会话运行时，在输入框写好下一条文字任务，点「排队」。最多排队 16 条，按顺序执行。可在输入框上方移除未开始的任务。附件请等队列结束后再发送。遇到审批时，打开标有「待审批」的会话，核对内容后决定是否允许本次操作。

关闭工作台窗口后，后台继续运行已派发的任务。再次打开同一数据目录会连接原进程。写任务的成员会话还可以连接独立工作树的 PTY 终端，收起面板可继续运行，点「停止终端」结束。交互终端需要支持 `command/exec` 的 Codex，在 Windows 上需要 MXC。会话消息和工具活动保存在本地数据库，终端仅在后台存活时保留最近的输出。

显式停止、任务失败或后台异常退出会暂停剩余队列。核对已执行的操作后再点「继续队列」。中断的回合保留已有回复，可点击「重新编辑」后另行发送。程序调用和恢复细节见[本地调度接口](docs/local-runtime.md)。

### 在输入框中使用指令

| 输入 | 效果 |
| --- | --- |
| `@研究助手` | 唤醒已配置的 Bot，使用它的职责和已绑定技能 |
| `/chat`、`/plan`、`/review` | 按会话权限对话、只读制定计划或只读审查。ACP 无法保证只读权限时会拒绝只读模式 |
| `$meeting-notes` | 追加已启用的技能。可同时指定多个，重复的只加载一次 |

例如输入 `@研究助手 /plan $source-review 比较两条技术路线，列出缺失证据`。候选菜单支持点击或用 ↑ ↓ 移动，再用 Tab 或 Enter 补全。按 Esc 收起。含空格的名称由补全自动加引号。每条消息可选一个 Bot 和一种模式。指令只用于本轮，手动调用 MCP 仍需确认。定时任务与浏览器客户端不会展开这些指令。

### 在输入框切换模型

输入框左下角有「模型」和「推理强度」两个下拉框。点选后立即保存。推理强度同时显示中文和 Codex 档位名，如「超高 · xhigh」。切换模型会保留新模型支持的档位，否则使用新模型的默认值。已知模型没有可选档位时，推理强度不可选。

模型菜单支持刷新本机 Codex 的模型列表、恢复默认值，也可以输入自定义模型 ID 后点「使用」。未列入目录的自定义模型提供 low、medium、high、xhigh 四个常用档位，实际支持情况由提供商决定。兼容 API 只显示模型选择，可选同一地址使用过的模型或输入模型 ID。

在模型菜单中点「模型提供商」可预览其他提供商的模型和推理等级。点「应用」保存组合，点外部关闭会放弃预览。预览期间输入框仍显示已生效的选择。旧版 CLI 未返回提供商列表时沿用本机配置。若程序无法启动或默认 OpenAI 提供商明确需要登录，工作台会暂停发送并保留草稿和引用。

在已有会话中切换只影响该会话的下一轮及之后的消息，保留历史、草稿和文件引用。执行中请等本轮结束或停止后再调整。在「新会话」中选择的组合会单独记住，供以后新建的对话使用。定时任务仍使用引擎设置。

## 扩展和自动化

| 功能 | 使用方式 |
| --- | --- |
| Bot | 维护职责说明、技能和授权的 MCP 服务。技能正文会随请求发送给所选引擎。 |
| 第三方技能 | 在技能管理中通过系统选择器导入本地 `SKILL.md` 或所在目录。审阅、启用后可用 `$` 调用或分配给 Bot。仅导入指令文本，不自动安装依赖或执行附带脚本。 |
| MCP | 支持 Streamable HTTP、`sse+https://…` 旧式 SSE 及本地 stdio。stdio 使用 JSON 字符串数组，第一项为程序绝对路径。连接测试会启动服务，请只添加可信程序。启用并授权后，从会话的「工具」手动确认调用。返回结果只在工具页展示。 |
| 定时任务 | 按本地时间每天、工作日或每周一运行，保存后手动启用。原生应用运行时才会触发，错过的当日任务可补跑一次。任务绑定项目、Bot 和指令，启动独立只读会话，不沿用附件。更换引擎后需重新启用。 |
| DeepSeek Harness | 使用本地 dsh headless 配置，可指定程序或 npm 包的 `lib/bin.js`。脚本入口需要 Node.js。 |
| 兼容 API | 填写 Chat Completions 完整地址、模型名和密钥环境变量名。支持 HTTPS 和本机 HTTP。可运行 `python scripts/demo_sse.py` 本地验证 SSE 流式回复。 |
| ACP | 以 `--acp /path/to/agent --acp-arg=--stdio` 启动，在引擎设置中选 ACP。每个参数重复一次 `--acp-arg`。ACP 的权限由外部程序控制，不参与定时任务。 |

## 数据和权限

- 桌面端直接调用 Rust 核心。仅 `--web` 模式启动本机 HTTP 服务，默认监听 `127.0.0.1` 的动态端口。链接含启动令牌，请勿分享。API 会校验 Host、Origin 和请求头令牌。
- 原有 `sessions.sqlite3` 可直接使用。桌面配置、会话引擎和文件引用存入新增的表。原项目、消息、远端会话 ID 和审批记录继续使用已有表。数据明文存放在 Windows 的 `%LOCALAPPDATA%\agent-one` 或 macOS 的 `~/Library/Application Support/agent-one`。使用 `--data-dir` 可以指定独立路径，工作树存放在其中的 `worktrees/` 下。
- 新建原生 Codex 会话默认只读，工作区可写模式按需审批。旧版及浏览器创建的 Codex 会话保留 `workspace-write` 和 `on-request`。工作区内的写入可能直接执行。只读请求中的额外写入审批会被拒绝。
- 引擎可加载自己的配置和工具，MCP 页面只管理工作台直接连接的服务。只打开可信项目，引用的文件内容会提供给选中的模型。运行位置和数据传输取决于引擎配置。

## 开发

请先阅读 [仓库开发规范](AGENTS.md) 和 [原生工作台模块约定与验收场景](docs/desktop.md)。

| 位置 | 职责 |
| --- | --- |
| [crates/adapter](crates/adapter/src/lib.rs) | Rust 契约、Codex 与 ACP 协议、stdio 传输 |
| [src/workbench.rs](src/workbench.rs)、[dispatch.rs](src/workbench/dispatch.rs) | 工作区、任务调度、会话复用、取消和审批路由 |
| [scheduler.rs](src/scheduler.rs)、[requests.rs](src/store/requests.rs) | 任务回执、等待状态、队列和重启恢复 |
| [src/store.rs](src/store.rs) | SQLite 持久化、消息合并和状态快照 |
| [src/git.rs](src/git.rs) | Git 状态、差异与工作树 |
| [src/api.rs](src/api.rs) | Axum 本机 API 与静态资源 |
| [src/main.rs](src/main.rs) | CLI、适配器注册与原生或 Web 模式选择 |
| [src/desktop/](src/desktop/mod.rs) | GPUI 窗口、会话、文件与 Git 操作 |
| [src/engines.rs](src/engines.rs) | DeepSeek Harness 与 Chat Completions 适配器 |
| [ui/](ui/) | 打包进二进制的 HTML、CSS 和原生 JavaScript |

扩展协议请看 [适配器契约](docs/adapters.md)。当前版本把模型调用和工具执行交给外部编程 Agent。旧 TypeScript 工程可从 Git 历史查看，原来的 LLM Runtime、AHF 和 Client 文档仅作历史设计参考。

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
```

默认测试使用临时仓库、SQLite、回环网络和模拟的 stdio 子进程。跨平台 Codex 测试覆盖只读拒绝、单次授权、图文输入、产物和重启恢复。已安装 Codex 的 Unix 环境还可以运行以下集成测试。第二个测试使用独立的 Codex 配置和本地模拟 Responses 服务，要求允许监听回环端口。

```sh
CODEX_HOME="$(mktemp -d)" cargo test --locked -p agent-adapter local_codex_handshake -- --ignored
cargo test --locked codex_local_round_trip -- --ignored
```
