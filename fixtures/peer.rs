// Standalone native stdio peer compiled by the cross-platform test.
use std::io::{self, BufRead};
fn main() {
    let stream = io::stdin();
    let mut lines = stream.lock().lines().map(Result::unwrap);
    assert!(lines.next().unwrap().contains("\"initialize\""));
    println!(r#"{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":"2025-06-18"}}}}"#);
    assert!(lines.next().unwrap().contains("notifications/initialized"));
    let request = lines.next().unwrap();
    if request.contains("tools/list") {
        println!(r#"{{"jsonrpc":"2.0","id":2,"result":{{"tools":[{{"name":"echo"}}]}}}}"#);
    } else {
        assert!(
            request.contains("tools/call") && request.contains("echo") && request.contains("中文")
        );
        println!(
            r#"{{"jsonrpc":"2.0","id":2,"result":{{"content":[{{"type":"text","text":"中文"}}]}}}}"#
        );
    }
}
