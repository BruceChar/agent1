//! A separate app-server connection for a user-operated terminal, never a model tool.
use super::Client;
use crate::{TerminalControl, rpc::Rpc};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{collections::VecDeque, path::Path, time::Duration};
use tokio::{
    sync::mpsc,
    time::{Instant, sleep_until, timeout},
};

const PROCESS: &str = "terminal";
const START: Duration = Duration::from_secs(20);
const ACK: Duration = Duration::from_secs(10);

fn size(cols: u16, rows: u16) -> Result<Value> {
    ensure!(
        (1..=1024).contains(&cols) && (1..=1024).contains(&rows),
        "终端宽高须在 1 到 1024 之间"
    );
    Ok(json!({"cols":cols,"rows":rows}))
}

fn start(cwd: &Path, cols: u16, rows: u16) -> Result<Value> {
    ensure!(cwd.is_absolute() && cwd.is_dir(), "工作树目录无效");
    #[cfg(windows)]
    let shell = {
        let system = std::env::var_os("SystemRoot").context("缺少系统目录")?;
        let cmd = Path::new(&system).join("System32").join("cmd.exe");
        ensure!(cmd.is_absolute() && cmd.is_file(), "找不到系统终端");
        json!([cmd, "/D"])
    };
    #[cfg(not(windows))]
    let shell = json!(["/bin/sh", "-i"]);
    Ok(json!({
        "processId": PROCESS, "command": shell, "tty": true,
        "size": size(cols,rows)?, "cwd": cwd.to_str().context("终端路径无法编码")?,
        "env": {"ENV":null,"BASH_ENV":null,"OPENAI_API_KEY":null,"CODEX_API_KEY":null},
        "disableTimeout":true, "disableOutputCap":true,
        "sandboxPolicy": {
            "type":"workspaceWrite", "writableRoots":[], "networkAccess":false,
            "excludeSlashTmp":true, "excludeTmpdirEnvVar":true
        }
    }))
}

fn control(command: TerminalControl) -> Result<(&'static str, Value)> {
    Ok(match command {
        TerminalControl::Write(bytes) => {
            ensure!(
                (1..=65536).contains(&bytes.len()),
                "终端输入为空或超过 64 KiB"
            );
            (
                "command/exec/write",
                json!({"processId":PROCESS,"deltaBase64":STANDARD.encode(bytes)}),
            )
        }
        TerminalControl::Resize { cols, rows } => (
            "command/exec/resize",
            json!({"processId":PROCESS,"size":size(cols,rows)?}),
        ),
        TerminalControl::Stop => ("command/exec/terminate", json!({"processId":PROCESS})),
    })
}

fn decode(msg: &Value) -> Result<Option<Vec<u8>>> {
    let data = &msg["params"];
    if msg["method"] != "command/exec/outputDelta" || data["processId"] != PROCESS {
        return Ok(None);
    }
    ensure!(data["capReached"] != true, "Codex 终端输出已截断");
    let encoded = data["deltaBase64"].as_str().context("终端输出缺少内容")?;
    ensure!(encoded.len() <= 1024 * 1024, "终端输出块过大");
    Ok(Some(STANDARD.decode(encoded).context("终端输出编码无效")?))
}

impl Client {
    pub(crate) async fn terminal(
        program: &Path,
        cwd: &Path,
        cols: u16,
        rows: u16,
        controls: &mut mpsc::Receiver<TerminalControl>,
        output: mpsc::Sender<Vec<u8>>,
    ) -> Result<i32> {
        let params = start(cwd, cols, rows)?;
        // Without an explicit sandbox implementation, Windows can silently ignore
        // the requested write boundary when the CLI is not configured yet.
        #[cfg(windows)]
        let args = [
            "-c",
            "windows.sandbox=mxc",
            "app-server",
            "--listen",
            "stdio://",
        ];
        #[cfg(not(windows))]
        let args = super::STDIO_ARGS;
        let mut client = timeout(START, Self::connect_with(program, cwd, &args))
            .await
            .context("连接 Codex 终端超时")??;
        let rpc = &mut client.rpc;
        let exec = rpc.request("command/exec", params).await?;
        let mut ready = false;
        let mut stopping = false;
        let mut pending = None;
        let mut queued = VecDeque::new();
        let mut deadline = Instant::now() + START;
        loop {
            // Drain controls before dispatching input, even when the shell is
            // silent or a previous write has not been acknowledged.
            let command = tokio::select! {
                biased;
                _ = output.closed(), if !stopping => TerminalControl::Stop,
                cmd = controls.recv(), if !stopping => match cmd {
                    None | Some(TerminalControl::Stop) => TerminalControl::Stop,
                    Some(cmd) => {
                        ensure!(queued.len() < 64, "终端待发送指令过多，已关闭连接");
                        queued.push_back(cmd);
                        continue;
                    }
                },
                _ = sleep_until(deadline), if !ready || pending.is_some() || stopping => {
                    bail!("Codex 终端响应超时");
                }
                _ = std::future::ready(()), if ready && pending.is_none() && !queued.is_empty() => {
                    queued.pop_front().unwrap()
                }
                msg = rpc.read() => {
                    let msg = msg?;
                    if let Some(result) = Rpc::response(&msg, exec)? {
                        return serde_json::from_value(result["exitCode"].clone())
                            .context("Codex 未返回终端退出码");
                    }
                    if let Some(id) = pending && Rpc::response(&msg,id)?.is_some() {
                        pending = None;
                    }
                    if let Some(bytes) = decode(&msg)? {
                        ready = true;
                        if !output.is_closed() {
                            match timeout(ACK, output.send(bytes)).await {
                                Ok(Ok(())) => {}
                                Ok(Err(_)) => continue,
                                Err(_) => bail!("终端输出接收超时"),
                            }
                        }
                    } else {
                        rpc.unsupported(&msg).await?;
                    }
                    continue;
                }
            };
            if matches!(command, TerminalControl::Stop) {
                stopping = true;
                queued.clear();
            }
            let (method, params) = control(command)?;
            pending = Some(rpc.request(method, params).await?);
            deadline = Instant::now() + ACK;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_terminal_frames_and_controls() {
        assert!(start(Path::new("."), 80, 24).is_err());
        assert!(size(0, 80).is_err());
        assert!(control(TerminalControl::Write(vec![0; 65537])).is_err());
        for data in [
            json!({"deltaBase64":"?"}),
            json!({"deltaBase64":"YQ==","capReached":true}),
        ] {
            let mut msg = json!({"method":"command/exec/outputDelta","params":data});
            msg["params"]["processId"] = json!(PROCESS);
            assert!(decode(&msg).is_err());
        }
    }
}
