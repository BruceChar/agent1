use std::io::Read;

fn main() {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    assert_eq!(
        args,
        [
            "--profile",
            "headless",
            "--permission-mode",
            "read-only",
            "--approval-policy",
            "never",
            "--json",
            "-"
        ]
    );
    let mut prompt = String::new();
    std::io::stdin().read_to_string(&mut prompt).unwrap();
    assert!(prompt.contains("整理资料"));
    println!(r#"{{"type":"session","sessionId":"example"}}"#);
    println!(r#"{{"type":"final","reason":{{"kind":"completed"}},"text":"已完成"}}"#);
    if prompt.contains("bad-exit") {
        std::process::exit(3);
    }
}
