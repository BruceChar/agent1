//! The user initiates every tools/list or tools/call operation. No model-directed execution.
use crate::{domain::Server, wire};
use anyhow::{Context, Result, bail, ensure};
use reqwest::{
    Url,
    blocking::{Client, Response},
};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{ChildStdin, ChildStdout, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

struct Process {
    input: ChildStdin,
    reader: BufReader<ChildStdout>,
    end: mpsc::Sender<()>,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.end.send(());
        if let Some(t) = self.worker.take() {
            let _ = t.join();
        }
    }
}
enum Channel {
    Http(Client, Url, String, Option<String>),
    Legacy(Client, Url, String, BufReader<Response>),
    Local(Process),
}
const VERSION: &str = "2025-06-18";
fn same_origin(a: &Url, b: &Url) -> bool {
    a.origin() == b.origin()
        && a.password().is_none()
        && a.username().is_empty()
        && b.username().is_empty()
        && b.password().is_none()
}
fn event_reply(r: &mut impl BufRead, id: u64) -> Result<Value> {
    let mut out = Value::Null;
    wire::events(r, &AtomicBool::new(false), |_, s| {
        if let Ok(m) = serde_json::from_str::<Value>(s) {
            if m["id"].as_u64() == Some(id) {
                out = m;
                return Ok(true);
            }
        }
        Ok(false)
    })?;
    Ok(out)
}
impl Channel {
    fn open(s: &Server, cancel: Arc<AtomicBool>) -> Result<Self> {
        if let Some(address) = s.address.strip_prefix("sse+") {
            let url = wire::endpoint(address)?;
            let c = wire::client()?;
            let response = wire::auth(c.get(url.clone()), &s.env)?
                .header("Accept", "text/event-stream")
                .send()?
                .error_for_status()?;
            let mut reader = BufReader::new(response);
            let mut post = None;
            wire::events(&mut reader, &cancel, |kind, data| {
                if kind != "endpoint" {
                    return Ok(false);
                }
                let target = url.join(data)?;
                ensure!(same_origin(&target, &url), "拒绝跨站发送 MCP 消息");
                post = Some(target);
                Ok(true)
            })?;
            return Ok(Self::Legacy(
                c,
                post.context("缺少 MCP 端点")?,
                s.env.clone(),
                reader,
            ));
        }
        if s.address.starts_with('[') {
            let args: Vec<String> = serde_json::from_str(&s.address)?;
            let exe = args.first().context("请输入程序路径")?;
            ensure!(
                std::path::Path::new(exe).is_absolute(),
                "本地服务必须使用绝对路径"
            );
            let mut cmd = Command::new(exe);
            cmd.args(&args[1..])
                .env_clear()
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            for k in [
                "SYSTEMROOT",
                "WINDIR",
                "PATH",
                "TMP",
                "TEMP",
                "TMPDIR",
                "LANG",
            ] {
                if let Some(v) = std::env::var_os(k) {
                    cmd.env(k, v);
                }
            }
            if !s.env.is_empty() {
                cmd.env(&s.env, std::env::var(&s.env).context("服务环境变量未设置")?);
            }
            #[cfg(target_os = "windows")]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x08000000);
            }
            let mut child = cmd.spawn()?;
            let pipe = child.stdout.take().context("stdio 不可用")?;
            let input = child.stdin.take().context("stdin 不可用")?;
            // Keep control of the child even while the protocol worker is blocked on stdout.
            let (end, signal) = mpsc::channel();
            let worker = std::thread::spawn(move || {
                let started = Instant::now();
                while started.elapsed() < Duration::from_secs(150)
                    && !cancel.load(Ordering::Relaxed)
                    && matches!(
                        signal.recv_timeout(Duration::from_millis(150)),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    )
                {
                    if matches!(child.try_wait(), Ok(Some(_))) {
                        return;
                    }
                }
                let _ = child.kill();
                let _ = child.wait();
            });
            return Ok(Self::Local(Process {
                input,
                end,
                worker: Some(worker),
                reader: BufReader::new(pipe),
            }));
        }
        Ok(Self::Http(
            wire::client()?,
            wire::endpoint(&s.address)?,
            s.env.clone(),
            None,
        ))
    }
    fn send(&mut self, method: &str, id: u64, params: Value) -> Result<Value> {
        let mut v = json!({"jsonrpc":"2.0","method":method,"params":params});
        if id != 0 {
            v["id"] = json!(id);
        }
        let msg: Value = match self {
            Self::Local(proc) => {
                let input = &mut proc.input;
                writeln!(input, "{v}")?;
                input.flush()?;
                if id == 0 {
                    return Ok(Value::Null);
                }
                loop {
                    let mut line = String::new();
                    let n = proc.reader.by_ref().take(4_194_305).read_line(&mut line)?;
                    ensure!(n > 0 && n <= 4_194_304, "服务已退出或消息过长");
                    let reply: Value = serde_json::from_str(&line)?;
                    if reply["id"].as_u64() == Some(id) {
                        break reply;
                    }
                }
            }
            Self::Legacy(c, url, key, reader) => {
                let status = wire::auth(c.post(url.clone()), key)?
                    .json(&v)
                    .send()
                    .map_err(|_| anyhow::anyhow!("旧版 SSE 消息发送失败"))?
                    .status();
                ensure!(status.is_success(), "MCP HTTP {status}");
                if id == 0 {
                    return Ok(Value::Null);
                }
                event_reply(reader, id)?
            }
            Self::Http(c, url, key, session) => {
                let mut req = wire::auth(c.post(url.clone()), key)?
                    .header("Accept", "application/json, text/event-stream")
                    .json(&v);
                if let Some(sid) = session.as_ref() {
                    req = req.header("Mcp-Session-Id", sid)
                }
                if id != 1 {
                    req = req.header("MCP-Protocol-Version", VERSION)
                }
                let res = req.send()?;
                ensure!(res.status().is_success(), "MCP HTTP {}", res.status());
                if id == 1 {
                    *session = res
                        .headers()
                        .get("mcp-session-id")
                        .and_then(|x| x.to_str().ok())
                        .map(str::to_string);
                }
                if id == 0 {
                    return Ok(Value::Null);
                }
                if res
                    .headers()
                    .get("content-type")
                    .and_then(|x| x.to_str().ok())
                    .unwrap_or("")
                    .contains("text/event-stream")
                {
                    event_reply(&mut BufReader::new(res), id)?
                } else {
                    serde_json::from_reader(res.take(4_194_304))?
                }
            }
        };
        ensure!(msg["id"].as_u64() == Some(id), "服务响应 ID 不匹配");
        if let Some(e) = msg.get("error") {
            bail!("服务返回错误 {}", e["code"])
        }
        msg.get("result").cloned().context("服务响应缺少 result")
    }
}
pub fn run(server: &Server, call: Option<(&str, Value)>, cancel: Arc<AtomicBool>) -> Result<Value> {
    if let Some((tool, args)) = &call {
        ensure!(
            server.enabled && server.tools.iter().any(|t| t == tool),
            "此工具未启用"
        );
        ensure!(args.is_object(), "工具参数必须是 JSON 对象");
    }
    let check = || {
        ensure!(!cancel.load(Ordering::Relaxed), "已停止");
        Ok::<_, anyhow::Error>(())
    };
    check()?;
    let mut c = Channel::open(server, cancel.clone())?;
    let protocol = if matches!(c, Channel::Legacy(..)) {
        "2024-11-05"
    } else {
        VERSION
    };
    check()?;
    let init = c.send(
        "initialize",
        1,
        json!({
            "protocolVersion":protocol,
            "clientInfo":{"name":"ade","version":"0.1.0"},
            "capabilities":{}
        }),
    )?;
    ensure!(
        init["protocolVersion"] == protocol,
        "不支持服务返回的协议版本 {}",
        init["protocolVersion"]
    );
    check()?;
    c.send("notifications/initialized", 0, json!({}))?;
    check()?;
    if let Some((tool, args)) = call {
        c.send("tools/call", 2, json!({"name":tool,"arguments":args}))
    } else {
        let mut res = c.send("tools/list", 2, json!({}))?;
        let mut all = Vec::new();
        for seq in 3..=34 {
            all.extend(
                res["tools"]
                    .as_array()
                    .context("未返回工具列表")?
                    .iter()
                    .filter_map(|t| t["name"].as_str().map(str::to_owned)),
            );
            let Some(next) = res["nextCursor"].as_str() else {
                return Ok(json!(all));
            };
            check()?;
            res = c.send("tools/list", seq, json!({"cursor":next}))?;
        }
        bail!("工具列表分页过多")
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn run(s: &Server, call: Option<(&str, Value)>) -> Result<Value> {
        super::run(s, call, Arc::default())
    }
    #[test]
    fn stdio_discovery_and_call() {
        let exe = std::env::temp_dir().join(format!(
            "ade-peer-{}{}",
            std::process::id(),
            std::env::consts::EXE_SUFFIX
        ));
        let status = Command::new("rustc")
            .args(["--edition=2024", "fixtures/peer.rs", "-o"])
            .arg(&exe)
            .status()
            .unwrap();
        assert!(status.success());
        let mut server = Server {
            name: "fixture".into(),
            address: json!([&exe]).to_string(),
            env: String::new(),
            tools: vec![],
            enabled: false,
        };
        let listed = run(&server, None).unwrap();
        assert_eq!(listed, json!(["echo"]));
        server.tools = serde_json::from_value(listed).unwrap();
        let echo = |s: &Server| run(s, Some(("echo", json!({"text":"中文"}))));
        assert!(echo(&server).is_err());
        server.enabled = true;
        assert_eq!(echo(&server).unwrap()["content"][0]["text"], "中文");
        std::fs::remove_file(exe).unwrap();
    }
    #[test]
    fn event_dispatch() {
        let mut stream = BufReader::new(
            &b"event: message\ndata: {\"id\":1}\n\ndata: {\"id\":2,\"result\":[1]}\n\n"[..],
        );
        assert_eq!(event_reply(&mut stream, 2).unwrap()["result"], json!([1]));
        assert!(!same_origin(
            &Url::parse("https://a.test/sse").unwrap(),
            &Url::parse("https://other.test/out").unwrap()
        ));
    }
    #[test]
    fn transport() {
        use std::{net::TcpListener, time::Duration};
        for (sse, legacy) in [(false, false), (true, false), (true, true)] {
            let socket = TcpListener::bind("127.0.0.1:0").unwrap();
            let mut addr = format!("http://{}/mcp", socket.local_addr().unwrap());
            if legacy {
                addr.insert_str(0, "sse+");
            }
            let t = std::thread::spawn(move || {
                let mut stream = None;
                if legacy {
                    let (mut conn, _) = socket.accept().unwrap();
                    let mut r = BufReader::new(&mut conn);
                    let mut header = String::new();
                    while !header.ends_with("\r\n\r\n") {
                        assert!(r.read_line(&mut header).unwrap() > 0);
                    }
                    assert!(header.starts_with("GET /mcp "));
                    write!(conn,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\nevent: endpoint\ndata: /submit?session=abc\n\n").unwrap();
                    stream = Some(conn);
                }
                for n in 0..3 {
                    let (mut conn, _) = socket.accept().unwrap();
                    conn.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                    let mut r = BufReader::new(&mut conn);
                    let mut len = 0;
                    loop {
                        let mut line = String::new();
                        r.read_line(&mut line).unwrap();
                        if line.starts_with("POST ") && legacy {
                            assert!(line.starts_with("POST /submit?session=abc "));
                        }
                        if line.trim().is_empty() {
                            break;
                        }
                        if let Some(l) = line.to_lowercase().strip_prefix("content-length: ") {
                            len = l.trim().parse::<usize>().unwrap()
                        }
                    }
                    let mut data = vec![0; len];
                    r.read_exact(&mut data).unwrap();
                    let msg: Value = serde_json::from_slice(&data).unwrap();
                    assert_eq!(
                        msg["method"],
                        ["initialize", "notifications/initialized", "tools/list"][n]
                    );
                    let out = match n {
                        0 => {
                            json!({"id":1,"result":{"protocolVersion":if legacy {"2024-11-05"}else{VERSION}}})
                        }
                        _ => json!({"id":2,"result":{"tools":[{"name":"notes"}]}}),
                    };
                    if let Some(ref mut out_stream) = stream {
                        write!(conn,"HTTP/1.1 202 Accepted\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").unwrap();
                        if n != 1 {
                            write!(out_stream, "event: message\ndata: {out}\n\n").unwrap();
                        }
                        continue;
                    }
                    let (mime, body) = if sse {
                        ("text/event-stream", format!("data: {out}\r\n\r\n"))
                    } else {
                        ("application/json", out.to_string())
                    };
                    write!(conn,"HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
                }
            });
            let server = Server {
                name: "notes".into(),
                address: addr,
                env: String::new(),
                tools: vec![],
                enabled: false,
            };
            assert_eq!(run(&server, None).unwrap(), json!(["notes"]));
            t.join().unwrap();
        }
    }
}
