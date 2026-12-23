#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
use agent_one::{agent, api, store, workbench};
#[cfg(any(windows, target_os = "macos"))]
mod desktop;
mod full;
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
    /// 打开试用包附带的完整 Orca 工作台，可指定项目路径
    #[arg(long, conflicts_with_all = ["web","smoke_test","codex","acp","port"])]
    full: bool,
    /// Start the native renderer and close after initialization (CI).
    #[arg(long, hide = true, conflicts_with = "web", requires = "data_dir")]
    smoke_test: bool,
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
    if path == std::path::Path::new("codex")
        && let Ok(bin) = agent::executable("", "codex")
    {
        return Ok(bin);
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

fn codex_executable(path: PathBuf, native: bool) -> Result<PathBuf> {
    // Keep the exact failed override so Settings can repair it. Never fall
    // back to a different provider executable for this launch.
    if native && path.components().count() > 1 && !path.is_file() {
        return Ok(std::path::absolute(path)?);
    }
    executable(path)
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
    if cli.full {
        let preview = full::FullWorkbench::discover(&data)?;
        return tokio::runtime::Runtime::new()?.block_on(preview.launch(cli.project.as_deref()));
    }
    let lock = File::create(data.join("instance.lock"))?;
    lock.try_lock().context("该数据目录已有 Agent One 在运行")?;
    let store = Store::new(Connection::open(data.join("sessions.sqlite3"))?)?;
    let project = match cli.project {
        Some(path) => store.project(&path)?,
        None => {
            let cwd = std::env::current_dir()?;
            // Finder can launch the bundle at the filesystem root.
            if let Some(last) = store.latest_project()?
                && store.path(&last)?.is_dir()
            {
                last
            } else if cwd.parent().is_some() {
                store.project(&cwd)?
            } else {
                let folder = data.join("workspace");
                fs::create_dir_all(&folder)?;
                store.project(&folder)?
            }
        }
    };
    let mut adapters: Vec<Arc<dyn Adapter>> = vec![Arc::new(Codex(codex_executable(
        cli.codex,
        !cli.web && cfg!(any(windows, target_os = "macos")),
    )?))];
    if let Some(program) = cli.acp {
        adapters.push(Arc::new(Acp {
            program: executable(program)?,
            args: cli.acp_arg,
        }));
    }
    let host = Workbench::new(store, adapters);
    let runtime = tokio::runtime::Runtime::new()?;
    #[cfg(any(windows, target_os = "macos"))]
    if !cli.web {
        let _entered = runtime.enter();
        return desktop::run(host, data, project, cli.smoke_test);
    }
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
    println!("Agent One  {url}");
    runtime.block_on(async {
        tokio::select! {
            result = server => result??,
            result = tokio::signal::ctrl_c() => result?,
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn full_workbench_is_explicit_and_separate_from_web_and_smoke_tests() {
        use super::{Cli, Parser};
        let args = Cli::try_parse_from(["agent-one", "--full", "项目 A"]).expect("full workbench");
        assert_eq!(args.project.unwrap(), std::path::PathBuf::from("项目 A"));
        for other in ["--smoke-test", "--web"] {
            assert!(
                Cli::try_parse_from(["agent-one", "--full", other, "--data-dir", "."]).is_err()
            );
        }
    }

    #[test]
    fn rejects_standalone_app_server_but_accepts_codex_in_the_workbench() {
        use super::{Cli, Parser};
        let err = Cli::try_parse_from(["agent-one", "--app-server", "."])
            .err()
            .expect("removed flag");
        assert_eq!(err.kind(), clap::error::ErrorKind::UnknownArgument);
        for args in [
            vec!["agent-one", "--codex", "codex", "."],
            vec!["agent-one", "--web", "--codex", "codex", "."],
        ] {
            assert!(Cli::try_parse_from(args).is_ok());
        }
    }

    #[test]
    fn missing_desktop_cli_allows_repair_in_settings() {
        let root = tempfile::tempdir().unwrap();
        let missing = root.path().join("uninstalled").join("codex");
        assert_eq!(
            super::codex_executable(missing.clone(), true).unwrap(),
            missing
        );
        assert!(super::codex_executable(missing, false).is_err());
    }
}
