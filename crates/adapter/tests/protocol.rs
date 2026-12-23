#![cfg(unix)]

use std::{fs, os::unix::fs::PermissionsExt, sync::Mutex, time::Duration};

use agent_adapter::{Acp, Adapter, Codex, Control, Event, OpenSession, Outcome};
use tempfile::TempDir;
use tokio::{sync::mpsc, time::timeout};

fn fixture(dir: &TempDir, script: &str) -> std::path::PathBuf {
    let path = dir.path().join("agent");
    fs::write(
        &path,
        format!(
            r#"#!/bin/sh
set -eu
expect() {{
    IFS= read -r line
    case "$line" in *"$1"*) ;; *) echo "expected $1, got $line" >&2; exit 1 ;; esac
}}
{script}
"#
        ),
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    path
}

fn opts(dir: &TempDir) -> OpenSession {
    OpenSession {
        cwd: dir.path().to_owned(),
        resume: None,
        provider: None,
        model: None,
    }
}

#[tokio::test]
async fn codex_stream_approval_and_interrupt() {
    let dir = TempDir::new().unwrap();
    let codex = Codex(fixture(
        &dir,
        r#"
test "$1" = app-server
expect initialize
echo '{"id":1,"result":{}}'
expect initialized
expect thread/start
echo '{"id":2,"result":{"thread":{"id":"t"},"sandbox":{"type":"workspaceWrite"}}}'
expect turn/start
echo '{"id":3,"result":{"turn":{"id":"a"}}}'
echo '{"method":"item/agentMessage/delta","params":{"threadId":"other","turnId":"a","itemId":"i","delta":"ignore"}}'
echo '{"method":"item/agentMessage/delta","params":{"threadId":"t","turnId":"a","itemId":"i","delta":"ok"}}'
echo '{"id":3,"method":"item/commandExecution/requestApproval","params":{"threadId":"t","turnId":"a","command":"pwd"}}'
expect '"decision":"decline"'
echo '{"method":"turn/completed","params":{"threadId":"t","turn":{"id":"a","status":"completed"}}}'
expect turn/start
echo '{"id":4,"result":{"turn":{"id":"b"}}}'
expect turn/interrupt
echo '{"method":"turn/completed","params":{"threadId":"t","turn":{"id":"b","status":"interrupted"}}}'
"#,
    ));
    let mut s = codex.open(opts(&dir)).await.unwrap();
    let (tx, mut rx) = mpsc::channel(4);
    let text = Mutex::new(String::new());
    let out = timeout(
        Duration::from_secs(5),
        s.prompt("hi".into(), &mut rx, &|event| {
            match event {
                Event::Text { text: t, .. } => text.lock().unwrap().push_str(&t),
                Event::Permission { request, .. } => tx
                    .try_send(Control::Decide {
                        request,
                        allow: false,
                    })
                    .unwrap(),
                _ => {}
            }
            Ok(())
        }),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(out, Outcome::Completed);
    assert_eq!(text.into_inner().unwrap(), "ok");
    tx.send(Control::Cancel).await.unwrap();
    assert_eq!(
        s.prompt("again".into(), &mut rx, &|_| Ok(()))
            .await
            .unwrap(),
        Outcome::Cancelled
    );
}

#[tokio::test]
async fn acp_load_ignores_replay_and_only_grants_once() {
    let dir = TempDir::new().unwrap();
    let acp = Acp {
        program: fixture(
            &dir,
            r#"
expect '"jsonrpc":"2.0"'
echo '{"id":1,"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true}}}'
expect session/load
echo '{"method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"old"}}}}'
echo '{"id":2,"result":{}}'
expect session/prompt
echo '{"method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"new"}}}}'
echo '{"id":"perm","method":"session/request_permission","params":{"sessionId":"s","toolCall":{"title":"read"},"options":[{"kind":"allow_always","optionId":"forever"},{"kind":"allow_once","optionId":"once"}]}}'
expect '"optionId":"once"'
echo '{"id":3,"result":{"stopReason":"end_turn"}}'
"#,
        ),
        args: vec![],
    };
    let mut s = acp
        .open(OpenSession {
            resume: Some("s".into()),
            ..opts(&dir)
        })
        .await
        .unwrap();
    let (tx, mut rx) = mpsc::channel(4);
    let events = Mutex::new(Vec::new());
    s.prompt("task".into(), &mut rx, &|e| {
        if let Event::Permission { request, .. } = &e {
            tx.try_send(Control::Decide {
                request: request.clone(),
                allow: true,
            })
            .unwrap();
        }
        events.lock().unwrap().push(e);
        Ok(())
    })
    .await
    .unwrap();
    let events = events.into_inner().unwrap();
    assert_eq!(events.len(), 2);
    assert!(matches!(&events[0], Event::Text{text,..} if text=="new"));
}

#[tokio::test]
#[ignore = "requires an installed Codex CLI"]
async fn local_codex_handshake() {
    let dir = TempDir::new().unwrap();
    let codex = Codex("codex".into());
    let session = timeout(Duration::from_secs(30), codex.open(opts(&dir)))
        .await
        .unwrap()
        .unwrap();
    assert!(!session.remote_id().is_empty());
}

#[tokio::test]
async fn acp_create_cancel_and_refuse_unsupported_resume() {
    let dir = TempDir::new().unwrap();
    let acp = Acp {
        program: fixture(
            &dir,
            r#"
expect initialize
echo '{"id":1,"result":{"protocolVersion":1,"agentCapabilities":{}}}'
expect session/new
echo '{"id":2,"result":{"sessionId":"fresh"}}'
expect session/prompt
expect session/cancel
echo '{"id":3,"result":{"stopReason":"cancelled"}}'
"#,
        ),
        args: vec![],
    };
    let mut s = acp.open(opts(&dir)).await.unwrap();
    assert_eq!(s.remote_id(), "fresh");
    let (tx, mut rx) = mpsc::channel(1);
    tx.send(Control::Cancel).await.unwrap();
    let result = timeout(
        Duration::from_secs(5),
        s.prompt("stop".into(), &mut rx, &|_| Ok(())),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(result, Outcome::Cancelled);
    let err = acp
        .open(OpenSession {
            resume: Some("fresh".into()),
            ..opts(&dir)
        })
        .await
        .err()
        .unwrap();
    assert!(err.to_string().contains("不支持恢复"));
}

#[tokio::test]
async fn acp_no_persistent_permission_and_rpc_errors_propagate() {
    let dir = TempDir::new().unwrap();
    let acp = Acp {
        program: fixture(
            &dir,
            r#"
expect initialize
echo '{"id":1,"result":{"protocolVersion":1}}'
expect session/new
echo '{"id":2,"result":{"sessionId":"s"}}'
expect session/prompt
echo '{"id":"r","method":"session/request_permission","params":{"sessionId":"s","toolCall":{"title":"write"},"options":[{"kind":"allow_always","optionId":"forever"}]}}'
expect '"outcome":"cancelled"'
echo '{"id":3,"error":{"code":-32000,"message":"access denied"}}'
"#,
        ),
        args: vec![],
    };
    let mut s = acp.open(opts(&dir)).await.unwrap();
    let (tx, mut rx) = mpsc::channel(2);
    let err = s
        .prompt("test".into(), &mut rx, &|e| {
            if let Event::Permission {
                request, can_allow, ..
            } = e
            {
                assert!(!can_allow);
                tx.try_send(Control::Decide {
                    request,
                    allow: true,
                })
                .unwrap();
            }
            Ok(())
        })
        .await
        .unwrap_err();
    assert!(err.to_string().contains("access denied"));
}
