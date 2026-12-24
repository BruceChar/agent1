//! Minimal stdio peer for the terminal protocol integration test.
use std::io::{self, BufRead};

fn main() {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    #[cfg(windows)]
    assert_eq!(
        args,
        [
            "-c",
            "windows.sandbox=mxc",
            "app-server",
            "--listen",
            "stdio://"
        ]
    );
    #[cfg(unix)]
    assert_eq!(args, ["app-server", "--listen", "stdio://"]);
    let mut lines = io::stdin().lock().lines();
    let mut next = |method: &str| {
        let line = lines.next().unwrap().unwrap();
        assert!(line.contains(&format!(r#""method":"{method}""#)));
        line
    };
    next("initialize");
    println!("{}", r#"{"id":1,"result":{}}"#);
    next("initialized");
    let start = next("command/exec");
    for field in [
        r#""tty":true"#,
        r#""type":"workspaceWrite""#,
        r#""networkAccess":false"#,
        r#""excludeSlashTmp":true"#,
        r#""excludeTmpdirEnvVar":true"#,
        r#""processId":"terminal""#,
        r#""cols":80"#,
    ] {
        assert!(start.contains(field));
    }
    #[cfg(windows)]
    assert!(start.contains(r#"cmd.exe","/D"]"#));
    #[cfg(unix)]
    assert!(start.contains(r#""command":["/bin/sh","-i"]"#));
    let cwd = std::env::current_dir().unwrap();
    if cwd.ends_with("silent") || cwd.ends_with("cancelled") {
        if cwd.ends_with("cancelled") {
            println!(
                "{}",
                r#"{"method":"command/exec/outputDelta","params":{"processId":"terminal","stream":"stdout","deltaBase64":"b2s=","capReached":false}}"#
            );
        }
        next("command/exec/terminate");
        println!("{}", r#"{"id":3,"result":{}}"#);
        println!(
            "{}",
            r#"{"id":2,"result":{"exitCode":1,"stdout":"","stderr":""}}"#
        );
        return;
    }
    println!(
        "{}",
        r#"{"method":"command/exec/outputDelta","params":{"processId":"other","stream":"stdout","deltaBase64":"WA==","capReached":false}}"#
    );
    println!(
        "{}",
        r#"{"method":"command/exec/outputDelta","params":{"processId":"terminal","stream":"stdout","deltaBase64":"b2s=","capReached":false}}"#
    );
    let input = next("command/exec/write");
    assert!(input.contains(r#""deltaBase64":"YQ0=""#));
    println!(
        "{}",
        r#"{"method":"command/exec/outputDelta","params":{"processId":"terminal","stream":"stdout","deltaBase64":"AP8=","capReached":false}}"#
    );
    if cwd.ends_with("pending") {
        // Leave the write unacknowledged. Stop must not depend on its response.
        next("command/exec/terminate");
        println!("{}", r#"{"id":4,"result":{}}"#);
        println!(
            "{}",
            r#"{"id":2,"result":{"exitCode":1,"stdout":"","stderr":""}}"#
        );
        return;
    }
    println!("{}", r#"{"id":3,"result":{}}"#);
    assert!(next("command/exec/resize").contains(r#""cols":120"#));
    println!("{}", r#"{"id":4,"result":{}}"#);
    println!(
        "{}",
        r#"{"method":"command/exec/outputDelta","params":{"processId":"terminal","stream":"stdout","deltaBase64":"ZG9uZQ==","capReached":false}}"#
    );
    next("command/exec/terminate");
    println!("{}", r#"{"id":5,"result":{}}"#);
    println!(
        "{}",
        r#"{"id":2,"result":{"exitCode":7,"stdout":"","stderr":""}}"#
    );
}
