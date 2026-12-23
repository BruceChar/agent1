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
    let options = next("method");
    if options.contains("model/list") {
        if !options.contains("modelProvider") {
            println!("{}", r#"{"id":2,"result":{"data":[]}}"#);
            next("config/read");
            println!(
                "{}",
                r#"{"id":3,"result":{"config":{"model_provider":"openai"}}}"#
            );
            next("modelProvider/list");
            println!(
                "{}",
                r#"{"id":4,"result":{"defaultProviderId":"openai","data":[]}}"#
            );
            assert!(next("account/read").contains(r#""refreshToken":false"#));
            println!(
                "{}",
                r#"{"id":5,"result":{"requiresOpenaiAuth":true,"account":null}}"#
            );
            return;
        }
        assert!(options.contains(r#""modelProvider":"lab""#));
        assert!(options.contains(r#""includeHidden":false"#));
        println!(
            "{}",
            r#"{"id":2,"result":{"data":[{"id":"primary","displayName":"Primary","isDefault":true,"defaultReasoningEffort":"low","supportedReasoningEfforts":[{"reasoningEffort":"low"},{"reasoningEffort":"high"}]},{"id":"secret","hidden":true}],"nextCursor":"page-2"}}"#
        );
        assert!(next("model/list").contains(r#""cursor":"page-2""#));
        println!(
            "{}",
            r#"{"id":3,"result":{"data":[{"id":"primary"},{"id":"alias","model":"compact","supportedReasoningEfforts":["low","low"]}]}}"#
        );
        next("config/read");
        println!(
            "{}",
            r#"{"id":4,"result":{"config":{"model":"compact","model_reasoning_effort":"low"}}}"#
        );
        next("modelProvider/list");
        println!(
            "{}",
            r#"{"id":5,"result":{"defaultProviderId":"lab","data":[{"id":"lab","name":"Lab"},{"id":"local","name":"Local"}]}}"#
        );
        return;
    }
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
        if !options.contains(r#""model":"compact""#) {
            assert!(!writable);
            println!(
                "{}",
                r#"{"id":2,"result":{"thread":{"id":"remote-thread"}}}"#
            );
            let prompt = next("turn/start");
            for fragment in [
                "计划模式",
                "source-review",
                "meeting-notes",
                "directive-check",
                "outside-marker",
            ] {
                assert!(prompt.contains(fragment), "missing {fragment}");
            }
            assert!(
                !prompt.contains("@研究助手")
                    && !prompt.contains("/plan")
                    && !prompt.contains("$meeting-notes")
            );
            println!("{}", r#"{"id":3,"result":{"turn":{"id":"t1"}}}"#);
            println!(
                "{}",
                r#"{"method":"item/completed","params":{"item":{"type":"agentMessage","id":"plan","text":"planned"}}}"#
            );
            println!(
                "{}",
                r#"{"method":"turn/completed","params":{"turn":{"id":"t1","status":"completed"}}}"#
            );
            return;
        }
        assert!(options.contains(r#""modelProvider":"lab""#));
        assert!(options.contains(r#""model":"compact""#));
    }
    println!(
        "{}",
        r#"{"id":2,"result":{"thread":{"id":"remote-thread"}}}"#
    );
    let prompt = next("turn/start");
    assert!(prompt.contains("meeting-notes"));
    if fresh {
        assert!(!prompt.contains(r#""model":"#) && !prompt.contains(r#""effort":"#));
    } else {
        assert!(prompt.contains(r#""model":"compact""#) && prompt.contains(r#""effort":"low""#));
    }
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
    if fresh && !writable {
        let turn = next("turn/start");
        assert!(turn.contains(r#""threadId":"remote-thread""#));
        assert!(turn.contains(r#""model":"primary""#) && turn.contains(r#""effort":"high""#));
        println!("{}", r#"{"id":4,"result":{"turn":{"id":"t2"}}}"#);
        println!(
            "{}",
            r#"{"method":"item/completed","params":{"item":{"type":"agentMessage","id":"b","text":"second"}}}"#
        );
        println!(
            "{}",
            r#"{"method":"turn/completed","params":{"turn":{"id":"t2","status":"completed"}}}"#
        );
    }
}
