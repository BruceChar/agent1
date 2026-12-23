//! DeepSeek Harness headless profile. Only the committed final answer enters chat.
use crate::{
    agent::{self, Update},
    domain::Model,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

fn npm_script(dir: &Path) -> Option<PathBuf> {
    [
        "node_modules/@deepseek-ai/dsh/lib/bin.js",
        "../@deepseek-ai/dsh/lib/bin.js",
        "../lib/node_modules/@deepseek-ai/dsh/lib/bin.js",
    ]
    .iter()
    .map(|s| dir.join(s))
    .find(|p| p.is_file())
}
pub fn program(custom: &str) -> Result<(PathBuf, Option<PathBuf>)> {
    let node = |path: PathBuf| -> Result<_> {
        ensure!(path.is_absolute() && path.is_file(), "找不到 dsh 脚本入口");
        Ok((agent::executable("", "node")?, Some(path)))
    };
    if !custom.is_empty() {
        let path = PathBuf::from(custom);
        ensure!(
            path.is_absolute() && path.is_file(),
            "请填写 dsh 的完整路径"
        );
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if matches!(ext.as_str(), "js" | "cjs" | "mjs") {
            return node(path);
        }
        if ext == "cmd" {
            return node(
                npm_script(path.parent().context("路径无效")?)
                    .context("未找到官方 dsh npm 包，请直接选择 lib/bin.js")?,
            );
        }
        return Ok((agent::executable(custom, "dsh")?, None));
    }
    if let Ok(path) = agent::executable("", "dsh") {
        return Ok((path, None));
    }
    let mut dirs =
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).collect::<Vec<_>>();
    if let Some(appdata) = std::env::var_os("APPDATA") {
        dirs.push(PathBuf::from(appdata).join("npm"));
    }
    for dir in dirs.iter().filter(|d| d.is_absolute()) {
        if let Some(script) = npm_script(dir) {
            return node(script);
        }
    }
    bail!("请先安装 DeepSeek Harness，或指定官方包的 lib/bin.js 路径")
}
pub fn run(
    model: &Model,
    root: &Path,
    messages: Vec<Value>,
    cancel: Arc<AtomicBool>,
    mut update: impl FnMut(Update),
) -> Result<()> {
    let (bin, script) = program(&model.bin)?;
    let mut cmd = agent::command(&bin, root);
    if let Some(js) = script {
        cmd.arg(js);
    }
    let policy = if model.writable {
        "workspace-write"
    } else {
        "read-only"
    };
    cmd.args([
        "--profile",
        "headless",
        "--permission-mode",
        policy,
        "--approval-policy",
        "never",
        "--json",
        "-",
    ]);
    update(Update::Activity("正在启动 DeepSeek Harness".into()));
    let mut child = cmd
        .spawn()
        .context("dsh 启动失败，请检查 Node 与入口配置")?;
    let mut stdin = child.stdin.take().context("dsh stdin")?;
    let reader = BufReader::new(child.stdout.take().context("dsh stdout")?);
    let guard = agent::watch(child, cancel.clone());
    let instructions = messages
        .first()
        .and_then(|m| m["content"].as_str())
        .unwrap_or("");
    writeln!(stdin, "{instructions}\n\n{}", agent::prompt(&messages))?;
    drop(stdin);
    let answer = read(reader, &cancel, &mut update)?;
    guard.wait()?;
    update(Update::Text(answer));
    Ok(())
}
fn read(
    mut stream: impl BufRead,
    cancel: &AtomicBool,
    mut update: impl FnMut(Update),
) -> Result<String> {
    let mut seen = false;
    let mut answer = None;
    loop {
        ensure!(!cancel.load(Ordering::Relaxed), "已停止");
        let mut line = String::new();
        let n = stream.by_ref().take(8 * 1024 * 1024).read_line(&mut line)?;
        if n == 0 {
            break;
        }
        ensure!(n < 8 * 1024 * 1024, "dsh 事件过长");
        if line.trim().is_empty() {
            continue;
        }
        let v: Value =
            serde_json::from_str(&line).context("dsh 未输出有效的 JSON，请核对 headless 版本")?;
        ensure!(answer.is_none(), "dsh 终止事件重复");
        let state = match v["type"].as_str() {
            Some("session") => {
                seen = true;
                "正在准备工作区"
            }
            Some("status") => "DeepSeek 正在处理",
            Some("text") => "正在整理回答",
            Some("tool_call") => "正在调用 dsh 工具",
            Some("tool_result") => "已收到 dsh 工具结果",
            Some("error") => bail!("dsh 启动或运行失败，请检查 headless 配置与模型授权"),
            Some("final") => {
                ensure!(
                    seen && v["reason"]["kind"] == "completed",
                    "dsh 未正常完成，请检查模型、授权与权限模式"
                );
                let text = v["text"].as_str().context("dsh 未返回答案")?;
                ensure!(text.len() <= 2_000_000, "dsh 输出过长");
                answer = Some(if text.is_empty() {
                    "任务已完成，请查看右侧产物。".to_owned()
                } else {
                    text.to_owned()
                });
                continue;
            }
            _ => continue,
        };
        update(Update::Activity(state.to_owned()));
    }
    answer.context("dsh 未返回完成事件，请检查 headless 环境和 API 授权")
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn headless_process_checks_exit_code() {
        let root = std::env::temp_dir();
        let exe = root.join(format!(
            "ade-headless-{}{}",
            std::process::id(),
            std::env::consts::EXE_SUFFIX
        ));
        assert!(
            std::process::Command::new("rustc")
                .args(["--edition=2024", "fixtures/headless.rs", "-o"])
                .arg(&exe)
                .status()
                .unwrap()
                .success()
        );
        let model = Model {
            engine: crate::domain::Engine::Dsh,
            bin: exe.to_string_lossy().into_owned(),
            ..Default::default()
        };
        for (task, ok) in [("整理资料", true), ("整理资料 bad-exit", false)] {
            let mut result = String::new();
            let run = run(
                &model,
                &root,
                vec![
                    serde_json::json!({"content":"bot"}),
                    serde_json::json!({"content":task}),
                ],
                Arc::default(),
                |u| {
                    if let Update::Text(s) = u {
                        result.push_str(&s)
                    }
                },
            );
            assert_eq!(run.is_ok(), ok);
            assert_eq!(result, if ok { "已完成" } else { "" });
        }
        std::fs::remove_file(exe).unwrap();
    }
    #[test]
    fn headless_events() {
        let events = r#"{"type":"session","sessionId":"example"}
{"type":"text","text":"intermediate"}
{"type":"tool_call"}
{"type":"final","reason":{"kind":"completed"},"text":"最终回复"}
"#;
        let cancel = AtomicBool::new(false);
        let mut activities = vec![];
        let answer = read(events.as_bytes(), &cancel, |u| {
            if let Update::Activity(a) = u {
                activities.push(a)
            }
        })
        .unwrap();
        assert_eq!(answer, "最终回复");
        assert_eq!(activities.len(), 3);
        for s in [
            events.replace("completed", "error"),
            events.lines().next().unwrap().to_owned(),
            String::from("{}"),
        ] {
            assert!(read(s.as_bytes(), &cancel, |_| {}).is_err());
        }
    }
}
