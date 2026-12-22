# Agent One

本地 Agent 开发环境（ADE）。用多个项目和会话组织编程任务，在同一窗口查看流式回复、审批命令、检查 Git 差异。需要并行修改同一个仓库时，可以从 HEAD 创建独立工作树。

## 启动

使用 Rust stable、Git 和支持 app-server 的 Codex CLI。本机验证版本为 Rust 1.95 和 Codex CLI 0.179.0。首次使用 Codex 前请在终端完成登录，工作台复用本机配置。

```sh
codex --version
cargo run --locked -- .
```

macOS 默认启动桌面窗口。也可以运行浏览器模式，打开终端输出的完整本机链接。其他平台默认使用浏览器模式。无需安装 Node 或 pnpm。

```sh
cargo run --locked -- --web /path/to/project
cargo run --locked -- --codex /path/to/codex /path/to/project
cargo run --locked -- --help
```

在 Mac 上运行 `scripts/package-macos.sh`，生成本机签名的 `target/release/Agent One.app`。该包供本地使用，未做 Apple 公证。用 Finder 打开后，点击「打开项目」并输入项目的绝对路径。

## 使用方式

- 在左侧打开项目。新会话首次发送时创建，默认使用 Codex。发送前可指定模型 ID，留空则使用 Agent 默认配置。按 Enter 发送，Shift+Enter 换行。
- 同一会话串行执行。不同会话可同时运行，默认共享选中项目的文件。需要隔离时，先在右侧点「新建工作树」，指定新分支。工作树从 HEAD 创建，不携带未提交修改，作为新项目打开。
- 点击文件查看相对 HEAD 的差异，包含暂存和未暂存的合并结果。未跟踪文件单独预览。回合开始、结束以及窗口重新获得焦点时刷新，也可手动刷新。
- 待审批的会话会在左侧提示。支持按次授权、拒绝和停止本轮。归档会话会释放连接、保留历史，在「已归档」中可恢复。归档不会删除工作树或分支。
- 从命令行增加一个 ACP v1 stdio Agent，之后在新会话底部的 Agent 列表选择 ACP。程序路径与参数分开传递，每个参数重复一次 `--acp-arg`。若该程序不需要参数，可省略此选项。

```sh
cargo run --locked -- --acp /path/to/agent --acp-arg=--stdio /path/to/project
```

ACP 进程需要自行配置好认证。恢复旧会话需要使用原来的 Agent，并且它要声明 `loadSession`。当前支持文本、计划、工具更新、权限选择和取消，不提供 ACP 客户端文件系统、终端或交互式登录能力。

## 本地数据和权限

- 服务只监听 `127.0.0.1`，默认动态端口，可用 `--port` 指定。浏览器链接含本次启动的访问令牌，请勿分享。API 会校验 Host、Origin 和请求头中的令牌。
- SQLite 明文保存项目、消息、工具输出、审批状态及远端会话 ID。macOS 默认数据目录为 `~/Library/Application Support/agent-one/`，可用 `--data-dir` 改到独立目录。单一数据目录同时只允许一个实例。工作树在该目录的 `worktrees/` 下，清理前请确认没有未提交内容。
- Codex 请求 `workspace-write` 和 `on-request`。审批只针对 Agent 主动发出的权限请求，工作区内操作可直接执行。额外权限请求默认不授予。ACP 的进程权限和沙箱由外部 Agent 自行管理，只配置可信的程序和项目。工作台不会自动接受永久授权。
- 本地运行指工作台和 Agent 客户端。任务内容是否传给云端取决于所用 Agent 及模型配置。

## 开发

| 位置 | 职责 |
| --- | --- |
| [crates/adapter](crates/adapter/src/lib.rs) | Rust 契约、Codex 与 ACP 协议、stdio 传输 |
| [src/workbench.rs](src/workbench.rs) | 调度、会话复用、取消和审批路由 |
| [src/store.rs](src/store.rs) | SQLite 持久化、消息合并和状态快照 |
| [src/git.rs](src/git.rs) | Git 状态、差异与工作树 |
| [src/api.rs](src/api.rs) | Axum 本机 API 与静态资源 |
| [src/main.rs](src/main.rs) | CLI、适配器注册、macOS Tao/Wry 窗口 |
| [ui/](ui/) | 打包进二进制的 HTML、CSS 和原生 JavaScript |

扩展协议请看 [适配器契约](docs/adapters.md)。此前的 TypeScript 工程保存在 `legacy/typescript/`，不参与 Cargo 构建。原来的 LLM Runtime、AHF 和 Client 文档是历史设计资料。当前版本把模型调用和工具执行交给外部编程 Agent，旧的 DeepSeek CLI、ReAct 和规划引擎未移植。

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
```

默认测试使用临时仓库、SQLite 和模拟的 stdio 子进程。已安装 Codex 的 Unix 环境还可以运行以下集成测试。第二个测试使用独立的 Codex 配置和本地模拟 Responses 服务，要求允许监听回环端口。

```sh
CODEX_HOME="$(mktemp -d)" cargo test --locked -p agent-adapter local_codex_handshake -- --ignored
cargo test --locked codex_local_round_trip -- --ignored
```
