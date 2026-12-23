# 参与 Agent One 开发

通用开发约定见 [AGENTS.md](AGENTS.md)。构建环境、命令和本机数据位置见 [README](README.md)。修改原生工作台之前，对照[模块职责和验收场景](docs/desktop.md)确定影响范围。修改引擎协议时同步更新[适配器契约](docs/adapters.md)和协议测试。

## 本地验证

1. 在独立分支工作。使用临时项目与独立 `--data-dir` 验证会话、文件选择和权限，避免将个人配置、真实凭据或对话写入测试。
2. 运行 `cargo fmt --all -- --check`、`cargo clippy --locked --workspace --all-targets -- -D warnings` 和 `cargo test --locked --workspace`。若修改独立编译的 Codex 测试程序，另运行 `rustfmt --edition 2024 --check fixtures/codex.rs`。
3. 涉及窗口的改动要实际运行客户端。检查新会话与历史会话、键盘和鼠标操作、快速切换时的草稿和错误提示。用临时目录执行 `cargo run --locked -- --smoke-test --data-dir <临时数据目录> <测试项目>` 可验证原生窗口自动启动和退出。

## 合入

在变更说明中列出用户可见行为、验证结果、未验证的平台或能力和回滚方式。核对 [Desktop](.github/workflows/desktop.yml) 对当前提交的 Windows 与 macOS 测试和打包结果。无 Metal 设备的主机只能检查 Mac 应用包及非图形运行路径，不能作为真机窗口验收依据。遵守仓库的评审和分支保护要求。
