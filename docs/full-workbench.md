# 完整工作台试用版

本分支同时保留 Agent One 的 Rust + GPUI 客户端和 [Orca v1.4.320](https://github.com/stablyai/orca/tree/c8fecc7869c364120d9b0c0b45bdf128e4a5a538)。用同一个本地目录对照操作，确认要保留的功能后再删减。试用前保留原有工作台，按需进入完整界面。

## 试用

解压完整目录，保留两个应用的相对位置。Windows 先打开 `agent-one.exe`，macOS 先打开 `Agent One.app`。在左下方点击「完整工作台」，等待另一个窗口就绪，在该窗口的侧栏选择刚加入的项目。可反复添加同一目录。完整工作台会创建自己的 Home 工作区，首次使用可能显示引导。

Windows 也可以在包目录中执行 `./agent-one.exe --full "D:\projects\demo"`，macOS 可执行 `"./Agent One.app/Contents/MacOS/agent-one" --full "$HOME/projects/demo"`。省略目录可直接进入完整工作台。直接双击包内的 Orca 会使用其默认配置，请从 Agent One 进入试用版。

上游主窗口有独立的导航、设置和快捷键。Agent One 的原生快捷键和 `@`、`/`、`$` 操作继续适用于原生窗口。两个程序退出时需分别关闭。

## 源码和运行边界

- `upstream/orca` 是完整 Git 子模块，固定到提交 `c8fecc7869c364120d9b0c0b45bdf128e4a5a538`。保留上游桌面、命令行、移动端、云端、原生辅助程序、插件、示例、测试和许可。上游按 MIT 授权，见 [许可声明](../THIRD_PARTY_NOTICES.md)。同版本的官方桌面发行包用于快速试用，也可单独编译子模块。
- 原生入口继续使用 Rust 的 Workbench、SQLite 和 Codex 适配器。只有点击「完整工作台」或传入 `--full` 才启动完整界面。只使用包内固定位置的运行程序，缺少组件时给出明确提示，保留原有会话和草稿。
- 完整工作台用独立的 Electron 用户数据目录，CLI 与桌面需指向同一个目录。通过 CLI 注册用户选择的项目。只传目录，不复制历史、草稿、模型密钥或既有 Orca 数据。首次使用按原版流程配置引擎和登录。两个窗口都能修改同一目录，请用独立 Git 工作树做相互隔离的实验。
- 试用包不会替用户部署云服务、配对移动设备、登录或连接第三方。移动应用、远端服务与本地桌面各有独立构建入口，外部服务仍需要相应账号与权限。

完整界面的配置位于 Agent One 数据目录的 `full-workbench/` 子目录。可用 `--data-dir` 选择独立的父目录。这是配置隔离，两个客户端仍使用同一个系统账户、Git、文件系统和机器上的工具。原版的 Home 文件夹、终端守护进程、系统协议、更新和外部工具配置可能使用用户主目录和系统设置。只打开信任的项目。

## 获取与编译源码

在 Agent One 仓库根目录执行下列命令。首次检出约五万个上游文件。Windows 建议把仓库放在较短的路径下。

```sh
git -c core.longpaths=true -c core.autocrlf=false submodule update --init --depth 1 upstream/orca
git submodule status upstream/orca
cargo build --release --locked --bin agent-one
```

完整源码位于 [upstream/orca](https://github.com/stablyai/orca/tree/c8fecc7869c364120d9b0c0b45bdf128e4a5a538)。修改时在子模块内创建开发分支，父仓库通过 Git 记录子模块提交。开发环境按[该版本的构建文档](https://github.com/stablyai/orca/blob/c8fecc7869c364120d9b0c0b45bdf128e4a5a538/docs/development.md)准备 Node 24、pnpm 12.18.0、Bun 1.5.0 和对应系统的原生工具链。移动端另有锁文件。

```sh
cd upstream/orca
pnpm install --frozen-lockfile
pnpm -C mobile install --frozen-lockfile
pnpm dev --worktree-profile
```

正式构建按上游环境使用 `pnpm run build:win` 或 `pnpm run build:mac`。在 Agent One 根目录组装试用包时，传 `--desktop` 并指定自行构建的 Windows 解包目录或 macOS 的 Orca.app，可验证本地改动。下列命令默认获取同一提交对应的官方桌面包，先校验 SHA-256，再解包。Windows 需要 7-Zip，macOS 需要先执行 `bash scripts/package-macos.sh --universal`，Intel 机器使用 `macos-x64`。输出路径应为新目录。

```sh
python scripts/full-preview.py windows-x64 --native target/release/agent-one.exe --output target/full-windows
python3 scripts/full-preview.py macos-arm64 --native "target/release/Agent One.app" --output target/full-arm64
```

如果已经下载了该版本的官方 Windows 安装包或对应架构的 Mac ZIP，可追加 `--archive` 和文件路径。Windows 安装包只解包，组装过程不会运行安装程序。

## 试用清单

| 功能组 | 如何比较 |
| --- | --- |
| 项目和 Git | 普通目录、仓库、工作树、分支、暂存、提交、差异与审查 |
| 智能体与终端 | 对话和终端两种模式、多个提供商、并行任务、续聊、等待、审批与交接 |
| 多面板 | 拆分、重新排列、编辑文件、预览、搜索、批注与产物 |
| 内置浏览器 | 本地页面、开发工具、设计模式与页面检查 |
| Bot 与自动化 | Bot 管理、分工、工作项、会话、通知、定时执行和历史 |
| 扩展 | Skills、MCP、插件、命令行与外部集成 |
| 远程工作 | SSH、服务器、端口、Web 客户端、手机配对与远程操作 |
| 第三方协作 | 按需连接 GitHub、Linear 或聊天服务，分别核查授权与撤销 |

## 验收和回退

核对 Git 子模块提交及文件树、发行包校验值和内部版本，验证启动、隔离、带空格和中文的项目路径、重复打开、缺少组件时的行为及原有原生回归测试。分开记录实际测试和需账号、设备才能验证的内容。试用结束关闭两个窗口，切回原生版本即可。不要删除试用数据目录，除非已确认不再需要其中的会话和设置。
