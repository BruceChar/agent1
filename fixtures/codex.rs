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
    assert_eq!(
        std::env::args().skip(2).collect::<Vec<_>>(),
        ["--listen", "stdio://"]
    );
    let hello = next("initialize");
    assert!(
        hello.contains("clientInfo")
            && hello.contains(r#""experimentalApi":false"#)
            && !hello.contains("jsonrpc")
    );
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
    if options.contains("wrong-resume") || options.contains("unsafe-sandbox") {
        println!(
            "{}",
            r#"{"id":2,"result":{"thread":{"id":"unsafe-sandbox"},"sandbox":{"type":"workspaceWrite"}}}"#
        );
        return;
    }
    if options.contains("protocol-v2") {
        println!(
            "{}",
            r#"{"id":2,"result":{"thread":{"id":"remote-thread"},"sandbox":{"type":"workspaceWrite"}}}"#
        );
        let input = next("turn/start");
        if input.contains("stop-now") {
            println!(
                "{}",
                r#"{"method":"turn/started","params":{"threadId":"remote-thread","turn":{"id":"old"}}}"#
            );
            println!("{}", r#"{"id":3,"result":{"turn":{"id":"live"}}}"#);
            assert!(next("turn/interrupt").contains(r#""turnId":"live""#));
            println!(
                "{}",
                r#"{"method":"turn/completed","params":{"threadId":"remote-thread","turn":{"id":"live","status":"interrupted"}}}"#
            );
            next("turn/start");
            println!(
                "{}",
                r#"{"id":4,"error":{"code":-32600,"message":"late interrupt"}}"#
            );
            println!("{}", r#"{"id":5,"result":{"turn":{"id":"new"}}}"#);
            println!(
                "{}",
                r#"{"method":"error","params":{"threadId":"remote-thread","turnId":"new","error":{"message":"quota exhausted"},"willRetry":false}}"#
            );
            println!(
                "{}",
                r#"{"method":"turn/completed","params":{"threadId":"remote-thread","turn":{"id":"new","status":"failed"}}}"#
            );
            return;
        }
        println!(
            "{}",
            r#"{"method":"turn/completed","params":{"threadId":"remote-thread","turn":{"id":"old","status":"completed"}}}"#
        );
        println!(
            "{}",
            r#"{"method":"item/agentMessage/delta","params":{"threadId":"remote-thread","turnId":"live","itemId":"m","delta":"第一段"}}"#
        );
        println!("{}", r#"{"id":3,"result":{"turn":{"id":"live"}}}"#);
        println!(
            "{}",
            r#"{"method":"turn/started","params":{"threadId":"remote-thread","turn":{"id":"old"}}}"#
        );
        println!(
            "{}",
            r#"{"method":"item/agentMessage/delta","params":{"threadId":"remote-thread","turnId":"old","itemId":"m","delta":"过期"}}"#
        );
        println!(
            "{}",
            r#"{"method":"item/agentMessage/delta","params":{"threadId":"remote-thread","turnId":"live","itemId":"m","delta":"第二段"}}"#
        );
        println!(
            "{}",
            r#"{"method":"error","params":{"threadId":"remote-thread","turnId":"live","error":{"message":"temporary"},"willRetry":true}}"#
        );
        println!(
            "{}",
            r#"{"method":"turn/plan/updated","params":{"threadId":"remote-thread","turnId":"live","plan":[{"step":"验证协议","status":"completed"}]}}"#
        );
        println!(
            "{}",
            r#"{"method":"item/started","params":{"threadId":"remote-thread","turnId":"live","item":{"id":"tool","type":"commandExecution","command":"demo","status":"inProgress"}}}"#
        );
        for delta in ["abc", "中文"] {
            println!("{}",r#"{"method":"item/commandExecution/outputDelta","params":{"threadId":"remote-thread","turnId":"live","itemId":"tool","delta":"TEXT"}}"#.replace("TEXT",delta));
        }
        println!(
            "{}",
            r#"{"method":"item/completed","params":{"threadId":"remote-thread","turnId":"live","item":{"id":"tool","type":"commandExecution","command":"demo","status":"completed","aggregatedOutput":null}}}"#
        );
        println!(
            "{}",
            r#"{"id":3,"method":"item/fileChange/requestApproval","params":{"threadId":"remote-thread","turnId":"live","itemId":"f","reason":"first"}}"#
        );
        println!(
            "{}",
            r#"{"method":"serverRequest/resolved","params":{"threadId":"remote-thread","requestId":3}}"#
        );
        println!(
            "{}",
            r#"{"id":"3","method":"item/commandExecution/requestApproval","params":{"threadId":"remote-thread","turnId":"live","itemId":"c","command":"second","availableDecisions":["acceptForSession","decline"]}}"#
        );
        let answer = next("decline");
        assert!(answer.contains(r#""id":"3""#));
        println!(
            "{}",
            r#"{"id":"p","method":"item/permissions/requestApproval","params":{"threadId":"remote-thread","turnId":"live","itemId":"p","permissions":{"network":{"enabled":true}}}}"#
        );
        next(r#""permissions":{}"#);
        println!(
            "{}",
            r#"{"method":"turn/completed","params":{"threadId":"remote-thread","turn":{"id":"live","status":"completed"}}}"#
        );
        return;
    }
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
                r#"{"id":2,"result":{"thread":{"id":"remote-thread"},"sandbox":{"type":"MODE"}}}"#
                    .replace(
                        "MODE",
                        if writable {
                            "workspaceWrite"
                        } else {
                            "readOnly"
                        }
                    )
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
                r#"{"method":"item/completed","params":{"threadId":"remote-thread","turnId":"t1","item":{"type":"agentMessage","id":"plan","text":"planned"}}}"#
            );
            println!(
                "{}",
                r#"{"method":"turn/completed","params":{"threadId":"remote-thread","turn":{"id":"t1","status":"completed"}}}"#
            );
            return;
        }
        assert!(options.contains(r#""modelProvider":"lab""#));
        assert!(options.contains(r#""model":"compact""#));
    }
    println!(
        "{}",
        r#"{"id":2,"result":{"thread":{"id":"remote-thread"},"sandbox":{"type":"MODE"}}}"#.replace(
            "MODE",
            if writable {
                "workspaceWrite"
            } else {
                "readOnly"
            }
        )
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
        r#"{"method":"item/agentMessage/delta","params":{"threadId":"remote-thread","turnId":"t1","itemId":"a","delta":"partial"}}"#
    );
    if fresh {
        println!(
            "{}",
            r#"{"method":"item/completed","params":{"threadId":"remote-thread","turnId":"t1","item":{"type":"agentMessage","id":"a","text":"first"}}}"#
        );
    } else {
        println!(
            "{}",
            r#"{"method":"item/completed","params":{"threadId":"remote-thread","turnId":"t1","item":{"type":"agentMessage","id":"a","text":"resumed"}}}"#
        );
    }
    println!(
        "{}",
        r#"{"method":"turn/completed","params":{"threadId":"remote-thread","turn":{"id":"t1","status":"completed"}}}"#
    );
    if fresh && !writable {
        let turn = next("turn/start");
        assert!(turn.contains(r#""threadId":"remote-thread""#));
        assert!(turn.contains(r#""model":"primary""#) && turn.contains(r#""effort":"high""#));
        println!("{}", r#"{"id":4,"result":{"turn":{"id":"t2"}}}"#);
        println!(
            "{}",
            r#"{"method":"item/completed","params":{"threadId":"remote-thread","turnId":"t2","item":{"type":"agentMessage","id":"b","text":"second"}}}"#
        );
        println!(
            "{}",
            r#"{"method":"turn/completed","params":{"threadId":"remote-thread","turn":{"id":"t2","status":"completed"}}}"#
        );
    }
}
