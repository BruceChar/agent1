mod api;
mod git;
mod store;
mod workbench;

use std::{
    fs::{self, File},
    path::PathBuf,
    sync::Arc,
};

use agent_adapter::{Acp, Adapter, Codex};
use anyhow::{Context, Result};
use clap::Parser;
use rusqlite::Connection;
use tokio::net::TcpListener;

use crate::{
    api::App,
    store::{Store, id},
    workbench::Workbench,
};

#[derive(Parser)]
#[command(version, about = "Agent One · 本地 Agent 开发工作台")]
struct Cli {
    /// 启动项目路径
    project: Option<PathBuf>,
    /// 仅启动浏览器版，输出本机访问链接
    #[arg(long)]
    web: bool,
    /// 本机端口，默认自动分配
    #[arg(long, default_value = "0")]
    port: u16,
    /// 会话数据库和独立工作树的存放位置
    #[arg(long)]
    data_dir: Option<PathBuf>,
    /// Codex CLI 可执行文件
    #[arg(long, default_value = "codex")]
    codex: PathBuf,
    /// 可选的 ACP v1 stdio Agent
    #[arg(long)]
    acp: Option<PathBuf>,
    /// 传给 ACP 进程的单个参数，可重复
    #[arg(long, requires = "acp", allow_hyphen_values = true)]
    acp_arg: Vec<String>,
}

fn executable(path: PathBuf) -> Result<PathBuf> {
    if path.components().count() > 1 {
        return Ok(path.canonicalize()?);
    }
    #[cfg(target_os = "macos")]
    if path == std::path::Path::new("codex") {
        // Finder does not inherit the terminal's PATH.
        let paths = std::env::var_os("PATH").unwrap_or_default();
        if !std::env::split_paths(&paths)
            .any(|dir| dir.is_absolute() && dir.join("codex").is_file())
        {
            for candidate in [
                "/opt/homebrew/bin/codex",
                "/usr/local/bin/codex",
                "/Applications/ChatGPT.app/Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex",
            ] {
                if std::path::Path::new(candidate).is_file() {
                    return Ok(candidate.into());
                }
            }
        }
    }
    Ok(path)
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let data = cli
        .data_dir
        .or_else(|| dirs::data_local_dir().map(|p| p.join("agent-one")))
        .context("请指定 --data-dir")?;
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(&data)?;
    let data = data.canonicalize()?;
    let lock = File::create(data.join("instance.lock"))?;
    lock.try_lock().context("该数据目录已有 Agent One 在运行")?;
    let store = Store::new(Connection::open(data.join("sessions.sqlite3"))?)?;
    let project = match cli.project {
        Some(path) => store.project(&path)?,
        None => {
            let cwd = std::env::current_dir()?;
            // Finder launches bundles at the filesystem root, which must never
            // become the implicit writable workspace.
            if cwd.parent().is_some() {
                store.project(&cwd)?
            } else {
                store.latest_project()?.unwrap_or_default()
            }
        }
    };
    let mut adapters: Vec<Arc<dyn Adapter>> = vec![Arc::new(Codex(executable(cli.codex)?))];
    if let Some(program) = cli.acp {
        adapters.push(Arc::new(Acp {
            program: executable(program)?,
            args: cli.acp_arg,
        }));
    }
    let host = Workbench::new(store, adapters);
    let runtime = tokio::runtime::Runtime::new()?;
    let listener = runtime.block_on(TcpListener::bind(("127.0.0.1", cli.port)))?;
    let address = listener.local_addr()?.to_string();
    let token = id();
    let url = format!("http://{address}/#{token}");
    let app = api::router(App {
        host,
        data,
        token,
        address,
        project,
    });
    let server = runtime.spawn(async move { axum::serve(listener, app).await });
    #[cfg(target_os = "macos")]
    if !cli.web {
        return desktop(url);
    }
    println!("Agent One  {url}");
    runtime.block_on(async {
        tokio::select! {
            result = server => result??,
            result = tokio::signal::ctrl_c() => result?,
        }
        Ok(())
    })
}

#[cfg(target_os = "macos")]
fn desktop(url: String) -> Result<()> {
    use tao::{
        dpi::LogicalSize,
        event::{Event, WindowEvent},
        event_loop::{ControlFlow, EventLoop},
        window::WindowBuilder,
    };
    let event_loop = EventLoop::new();
    let window = WindowBuilder::new()
        .with_title("Agent One")
        .with_inner_size(LogicalSize::new(1410, 900))
        .with_min_inner_size(LogicalSize::new(820, 560))
        .build(&event_loop)?;
    let root = url.split('#').next().unwrap().to_owned();
    let webview = wry::WebViewBuilder::new()
        .with_url(&url)
        .with_navigation_handler(move |dest| dest.split('#').next() == Some(root.as_str()))
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .build(&window)?;
    event_loop.run(move |event, _, flow| {
        let _ = (&webview, &window);
        *flow = ControlFlow::Wait;
        if let Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        } = event
        {
            *flow = ControlFlow::Exit;
        }
    });
}

#[cfg(test)]
mod tests;
