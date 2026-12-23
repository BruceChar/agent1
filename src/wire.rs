//! Network code runs on worker threads only. The renderer never waits on a socket.
use anyhow::{Context, Result, anyhow, bail, ensure};
use reqwest::blocking::{Client, RequestBuilder};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

pub fn endpoint(text: &str) -> Result<reqwest::Url> {
    let url = reqwest::Url::parse(text).context("地址格式不正确")?;
    ensure!(
        url.scheme() == "https"
            || (url.scheme() == "http"
                && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))),
        "请用 HTTPS 或本机 HTTP 地址"
    );
    ensure!(
        url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "请使用不含用户信息、参数或密钥的地址"
    );
    Ok(url)
}
pub fn client() -> Result<Client> {
    Ok(Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(12))
        .timeout(Duration::from_secs(150))
        .build()?)
}
pub fn auth(r: RequestBuilder, key: &str) -> Result<RequestBuilder> {
    if key.is_empty() {
        return Ok(r);
    }
    ensure!(
        key.len() <= 80
            && key
                .bytes()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_'),
        "此处需要环境变量名，请勿粘贴密钥"
    );
    let value = std::env::var(key).with_context(|| format!("未设置环境变量 {key}"))?;
    ensure!(!value.trim().is_empty(), "环境变量为空");
    Ok(r.bearer_auth(value.trim()))
}

// A CR can end a line on its own, so don't wait for the next network packet
// to determine whether an LF follows. Skip that optional LF on the next read.
fn sse_line(r: &mut impl BufRead, bytes: &mut Vec<u8>, after_cr: &mut bool) -> Result<()> {
    bytes.clear();
    loop {
        let chunk = r.fill_buf()?;
        ensure!(!chunk.is_empty(), "流已中断，保留收到的内容");
        if std::mem::take(after_cr) && chunk[0] == b'\n' {
            r.consume(1);
            continue;
        }
        let len = chunk
            .iter()
            .position(|b| matches!(b, b'\r' | b'\n'))
            .unwrap_or(chunk.len());
        ensure!(bytes.len() + len <= 2_097_152, "事件行过长");
        bytes.extend_from_slice(&chunk[..len]);
        if len < chunk.len() {
            *after_cr = chunk[len] == b'\r';
            r.consume(len + 1);
            return Ok(());
        }
        r.consume(len);
    }
}

// Use the event boundary, not HTTP chunks, to decide when UTF-8 and JSON can be decoded.
pub fn events<R: BufRead>(
    mut r: R,
    cancel: &AtomicBool,
    mut handle: impl FnMut(&str, &str) -> Result<bool>,
) -> Result<()> {
    let (mut bytes, mut data, mut kind) = (Vec::new(), String::new(), String::new());
    let mut initial = true;
    let mut after_cr = false;
    loop {
        ensure!(!cancel.load(Ordering::Relaxed), "已停止");
        sse_line(&mut r, &mut bytes, &mut after_cr)?;
        let mut line = std::str::from_utf8(&bytes)?;
        if initial {
            line = line.trim_start_matches('\u{feff}');
            initial = false;
        }
        if line.is_empty() {
            if !data.is_empty() {
                data.pop();
                if handle(&kind, &data)? {
                    return Ok(());
                }
            }
            kind.clear();
            data.clear();
            continue;
        }
        let (k, v) = line.split_once(':').unwrap_or((line, ""));
        let v = v.strip_prefix(' ').unwrap_or(v);
        match k {
            "data" => {
                ensure!(data.len() + v.len() <= 4_194_304, "事件过大");
                data.push_str(v);
                data.push('\n')
            }
            "event" => kind = v.to_string(),
            _ => {}
        }
    }
}

pub fn chat(
    url: &str,
    model: &str,
    key: &str,
    messages: Vec<Value>,
    cancel: &AtomicBool,
    mut send: impl FnMut(String),
) -> Result<()> {
    let res = auth(client()?.post(endpoint(url)?), key)?
        .header("Accept", "text/event-stream")
        .json(&json!({"model":model,"messages":messages,"stream":true}))
        .send()
        .context("无法连接模型服务")?;
    ensure!(res.status().is_success(), "模型返回 HTTP {}", res.status());
    if !res
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase()
        .contains("text/event-stream")
    {
        let v: Value = serde_json::from_reader(res.take(4_194_304))?;
        send(
            v.pointer("/choices/0/message/content")
                .and_then(Value::as_str)
                .context("响应格式不符，请确认使用 Chat Completions 接口")?
                .into(),
        );
        return Ok(());
    }
    let mut finished = false;
    let mut count = 0;
    events(BufReader::new(res), cancel, |kind, data| {
        if data.trim() == "[DONE]" {
            ensure!(count > 0, "模型没有返回文字");
            return Ok(true);
        }
        if data.is_empty() {
            return Ok(false);
        }
        let v: Value = serde_json::from_str(data).context("无法解析模型事件")?;
        if kind == "error" || v.get("error").is_some() {
            bail!("模型报告请求错误，请检查模型和授权")
        }
        if let Some(t) = v
            .pointer("/choices/0/delta/content")
            .and_then(Value::as_str)
        {
            count += t.len();
            ensure!(count <= 2_000_000, "本次输出超过长度上限");
            if !t.is_empty() {
                send(t.to_owned())
            }
        }
        if let Some(reason) = v
            .pointer("/choices/0/finish_reason")
            .and_then(Value::as_str)
        {
            match reason {
                "length" => bail!("回复达到长度上限，已保留收到的内容"),
                "content_filter" => bail!("模型服务过滤了部分内容"),
                "tool_calls" | "function_call" => {
                    bail!("服务请求调用外部工具，请手动选择工具并确认")
                }
                _ => {}
            }
            finished = true;
            if count == 0 {
                return Err(anyhow!("未收到可显示的回复"));
            }
        }
        Ok(finished)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn split_utf8_and_multiline() {
        let example = "\u{feff}: heartbeat\r\nid: 1\r\nevent: update\r\ndata: 中\r\ndata: 文\r\n\r\ndata: [DONE]\n\n";
        let mut got = vec![];
        events(
            BufReader::with_capacity(1, example.as_bytes()),
            &AtomicBool::new(false),
            |t, x| {
                got.push((t.to_owned(), x.to_owned()));
                Ok(x == "[DONE]")
            },
        )
        .unwrap();
        assert_eq!(got[0], ("update".into(), "中\n文".into()));
        assert_eq!(got.len(), 2)
    }
    #[test]
    fn cr_only_and_chunk_boundaries() {
        for sep in ["\r", "\n", "\r\n"] {
            let source = format!("data: 测试{sep}data: 下一行{sep}{sep}");
            for n in 1..=source.len() {
                events(
                    BufReader::with_capacity(n, source.as_bytes()),
                    &AtomicBool::new(false),
                    |_, text| {
                        assert_eq!(text, "测试\n下一行");
                        Ok(true)
                    },
                )
                .unwrap();
            }
        }
    }
    #[test]
    fn cancel_and_disconnect() {
        for stopped in [true, false] {
            assert!(
                events(
                    &b"data: incomplete"[..],
                    &AtomicBool::new(stopped),
                    |_, _| Ok(false)
                )
                .is_err()
            )
        }
    }
    #[test]
    fn no_remote_plaintext() {
        assert!(endpoint("http://example.org/a").is_err());
        assert!(endpoint("https://example.org/api?key=aaa").is_err());
        assert!(endpoint("http://127.0.0.1:8000/v1").is_ok());
    }
    #[test]
    fn loopback_stream() {
        use std::{io::Write, net::TcpListener};
        let s = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1/chat/completions", s.local_addr().unwrap());
        let j = std::thread::spawn(move || {
            let (mut conn, _) = s.accept().unwrap();
            let mut buf = [0; 8192];
            let _ = conn.read(&mut buf).unwrap();
            let response = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"你好\"}}]}\n\ndata: [DONE]\n\n";
            for b in response.as_bytes().chunks(2) {
                conn.write_all(b).unwrap();
            }
        });
        let mut out = String::new();
        chat(&url, "demo", "", vec![], &AtomicBool::new(false), |t| {
            out.push_str(&t)
        })
        .unwrap();
        j.join().unwrap();
        assert_eq!(out, "你好")
    }
}
