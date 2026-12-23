//! Standalone stdio fixture. Built by the workspace test with the host rustc.
use std::io::{self, BufRead};

fn main() {
    assert_eq!(std::env::args().nth(1).as_deref(), Some("app-server"));
    let stdin = io::stdin();
    let mut lines = stdin.lock().lines();
    let mut next = |pattern: &str| {
        let line = lines.next().expect("request").unwrap();
        assert!(line.contains(pattern), "missing {pattern} in {line}");
        line
    };
    next("initialize");
    println!("{}", r#"{"id":1,"result":{}}"#);
    next("initialized");
    let options = next("thread/");
    let fresh = options.contains("thread/start");
    let writable = options.contains("workspace-write");
    assert!(if writable {
        options.contains("on-request")
    } else {
        options.contains("read-only") && options.contains("never")
    });
    if !fresh {
        assert!(options.contains("thread/resume") && options.contains("remote-thread"));
        assert!(options.contains("excludeTurns"));
    }
    println!(
        "{}",
        r#"{"id":2,"result":{"thread":{"id":"remote-thread"}}}"#
    );
    let prompt = next("turn/start");
    assert!(prompt.contains("meeting-notes"));
    if fresh && !writable {
        assert!(
            prompt.contains("fixture-1234")
                && prompt.contains("localImage")
                && prompt.contains("example.png")
        );
    }
    println!("{}", r#"{"id":3,"result":{"turn":{"id":"t1"}}}"#);
    println!(
        "{}",
        r#"{"id":"permission","method":"item/commandExecution/requestApproval","params":{"threadId":"remote-thread","turnId":"t1","command":"echo ok"}}"#
    );
    if writable {
        next("accept");
        std::fs::write("result.md", "approved").unwrap();
    } else {
        next("decline");
    }
    println!(
        "{}",
        r#"{"method":"item/agentMessage/delta","params":{"itemId":"a","delta":"partial"}}"#
    );
    if fresh {
        println!(
            "{}",
            r#"{"method":"item/completed","params":{"item":{"type":"agentMessage","id":"a","text":"first"}}}"#
        );
    } else {
        println!(
            "{}",
            r#"{"method":"item/completed","params":{"item":{"type":"agentMessage","id":"a","text":"resumed"}}}"#
        );
    }
    println!(
        "{}",
        r#"{"method":"turn/completed","params":{"turn":{"id":"t1","status":"completed"}}}"#
    );
}
