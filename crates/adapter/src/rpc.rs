use std::{collections::HashMap, path::Path, process::Stdio, time::Duration};

use anyhow::{Context, Result, bail};
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::{
    io::AsyncWriteExt,
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::mpsc,
    time::{Instant, sleep_until, timeout},
};
use tokio_util::codec::{FramedRead, LinesCodec};
use uuid::Uuid;

use crate::{Control, Emit, Event};

pub struct Rpc {
    _child: Child,
    input: ChildStdin,
    output: FramedRead<ChildStdout, LinesCodec>,
    next_id: u64,
    jsonrpc: bool,
    pending: HashMap<String, Decision>,
    cancel_deadline: Option<Instant>,
}

struct Decision {
    id: Value,
    yes: Option<Value>,
    no: Value,
}

pub enum Incoming {
    Message(Value),
    Cancel,
}

impl Rpc {
    pub fn spawn(program: &Path, args: &[String], cwd: &Path, jsonrpc: bool) -> Result<Self> {
        let mut command = Command::new(program);
        #[cfg(windows)]
        command.creation_flags(0x08000000);
        let mut child = command
            .args(args)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("无法启动 {}，请检查安装和 PATH", program.display()))?;
        let input = child.stdin.take().unwrap();
        let output = FramedRead::new(
            child.stdout.take().unwrap(),
            LinesCodec::new_with_max_length(16 * 1024 * 1024),
        );
        Ok(Self {
            _child: child,
            input,
            output,
            next_id: 0,
            jsonrpc,
            pending: HashMap::new(),
            cancel_deadline: None,
        })
    }

    async fn send(&mut self, mut msg: Value) -> Result<()> {
        if self.jsonrpc {
            msg["jsonrpc"] = json!("2.0");
        }
        let mut buf = serde_json::to_vec(&msg)?;
        buf.push(b'\n');
        timeout(Duration::from_secs(10), self.input.write_all(&buf)).await??;
        Ok(())
    }

    pub async fn request(&mut self, method: &str, params: Value) -> Result<u64> {
        self.next_id += 1;
        self.send(json!({"id": self.next_id, "method": method, "params": params}))
            .await?;
        Ok(self.next_id)
    }

    pub async fn notify(&mut self, method: &str, params: Value) -> Result<()> {
        self.send(json!({"method":method,"params":params})).await
    }

    pub async fn reply(&mut self, id: &Value, result: Value) -> Result<()> {
        self.send(json!({"id":id,"result":result})).await
    }

    pub async fn unsupported(&mut self, msg: &Value) -> Result<()> {
        if let (Some(id), Some(_)) = (msg.get("id"), msg.get("method")) {
            self.send(
                json!({"id":id,"error":{"code":-32601,"message":"Unsupported client method"}}),
            )
            .await?;
        }
        Ok(())
    }

    pub(crate) async fn read(&mut self) -> Result<Value> {
        let line = self.output.next().await.context("Agent 进程已退出")??;
        let msg: Value = serde_json::from_str(&line).context("Agent 返回无效的 JSON")?;
        anyhow::ensure!(msg.is_object(), "Agent 消息不是 JSON 对象");
        Ok(msg)
    }

    // Responses may arrive after the next turn has started. Server requests
    // also have IDs, but live in a separate namespace.
    pub fn response(msg: &Value, id: u64) -> Result<Option<&Value>> {
        if msg.get("method").is_some() || msg["id"] != id {
            return Ok(None);
        }
        if let Some(e) = msg.get("error") {
            bail!(
                "Agent RPC: {}",
                e["message"].as_str().unwrap_or("unknown error")
            );
        }
        Ok(Some(msg.get("result").context("RPC 缺少 result")?))
    }

    // Only used before prompting. Ignore history replay during resume/load.
    pub async fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.request(method, params).await?;
        loop {
            let msg = self.read().await?;
            if let Some(result) = Self::response(&msg, id)? {
                return Ok(result.clone());
            }
            self.unsupported(&msg).await?;
        }
    }

    pub fn permission(
        &mut self,
        id: &Value,
        title: String,
        detail: String,
        yes: Option<Value>,
        no: Value,
        emit: Emit<'_>,
    ) -> Result<()> {
        anyhow::ensure!(id.is_i64() || id.is_string(), "审批请求 ID 无效");
        anyhow::ensure!(
            !self.pending.values().any(|d| &d.id == id),
            "审批请求 ID 重复"
        );
        let request = Uuid::new_v4().to_string();
        let can_allow = yes.is_some();
        self.pending.insert(
            request.clone(),
            Decision {
                id: id.clone(),
                yes,
                no,
            },
        );
        emit(Event::Permission {
            request,
            title,
            detail,
            can_allow,
        })
    }

    pub fn resolve(&mut self, id: &Value) -> Option<String> {
        let key = self.pending.iter().find(|(_, d)| &d.id == id)?.0.clone();
        self.pending.remove(&key);
        Some(key)
    }

    pub fn end_turn(&mut self) -> bool {
        self.pending.clear();
        self.cancel_deadline.take().is_some()
    }

    pub async fn next(&mut self, controls: &mut mpsc::Receiver<Control>) -> Result<Incoming> {
        loop {
            let deadline = self.cancel_deadline;
            tokio::select! {
                biased;
                _ = async { if let Some(d) = deadline { sleep_until(d).await } else { std::future::pending().await } } => {
                    bail!("取消超时，已关闭 Agent 连接");
                }
                cmd = controls.recv() => match cmd.context("会话已关闭")? {
                    Control::Cancel if deadline.is_none() => {
                        self.cancel_deadline = Some(Instant::now() + Duration::from_secs(8));
                        return Ok(Incoming::Cancel);
                    }
                    Control::Cancel => {}
                    Control::Decide {request, allow} => {
                        if let Some(d) = self.pending.remove(&request) {
                            let result = if allow && deadline.is_none() { d.yes.unwrap_or(d.no) } else { d.no };
                            self.reply(&d.id, result).await?;
                        }
                    }
                },
                msg = self.read() => return Ok(Incoming::Message(msg?)),
            }
        }
    }
}

pub fn required(v: &Value) -> Result<&str> {
    v.as_str()
        .filter(|s| !s.is_empty())
        .context("Agent 返回的数据缺少必要字段")
}
