use agent_adapter::{Codex, TerminalControl};
use anyhow::{Result, ensure};
use std::time::Duration;
use tokio::{sync::mpsc, time::timeout};

#[tokio::test]
async fn terminal_routes_only_its_bytes_and_stops_with_the_owner() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let cwd = temp.path().canonicalize()?;
    let bin = cwd.join(format!("fixture{}", std::env::consts::EXE_SUFFIX));
    ensure!(
        std::process::Command::new("rustc")
            .args(["--edition=2024", "tests/fixtures/terminal.rs", "-o"])
            .arg(&bin)
            .status()?
            .success(),
        "fixture build"
    );
    let codex = Codex(bin);
    for explicit_stop in [true, false] {
        let (tx, mut rx) = mpsc::channel(4);
        let (out, mut stream) = mpsc::channel(4);
        tx.try_send(TerminalControl::Write(b"a\r".to_vec()))?;
        tx.try_send(TerminalControl::Resize {
            cols: 120,
            rows: 40,
        })?;
        let owner = async move {
            assert_eq!(stream.recv().await.unwrap(), b"ok");
            assert_eq!(stream.recv().await.unwrap(), [0, 255]);
            assert_eq!(stream.recv().await.unwrap(), b"done");
            if explicit_stop {
                tx.try_send(TerminalControl::Stop).unwrap();
            }
            drop(tx);
            assert!(stream.recv().await.is_none());
        };
        let (exit, ()) = timeout(Duration::from_secs(8), async {
            tokio::join!(codex.terminal(&cwd, 80, 24, &mut rx, out), owner)
        })
        .await?;
        assert_eq!(exit?, 7);
    }
    let silent = cwd.join("silent");
    std::fs::create_dir(&silent)?;
    for explicit_stop in [true, false] {
        let (tx, mut rx) = mpsc::channel(1);
        let (out, stream) = mpsc::channel(1);
        if explicit_stop {
            tx.try_send(TerminalControl::Stop)?;
        } else {
            drop(stream);
        }
        let exit = timeout(
            Duration::from_secs(3),
            codex.terminal(&silent, 80, 24, &mut rx, out),
        )
        .await??;
        assert_eq!(exit, 1);
    }
    for mode in ["cancelled", "silent", "pending"] {
        let work = cwd.join(mode);
        std::fs::create_dir_all(&work)?;
        let (tx, mut rx) = mpsc::channel(2);
        let (out, mut stream) = mpsc::channel(4);
        let owner = async move {
            if mode == "pending" {
                tx.try_send(TerminalControl::Write(b"a\r".to_vec()))
                    .unwrap();
                assert_eq!(stream.recv().await.unwrap(), b"ok");
                assert_eq!(stream.recv().await.unwrap(), [0, 255]);
            }
            tx.try_send(TerminalControl::Write(b"cancelled\r".to_vec()))
                .unwrap();
            tx.try_send(TerminalControl::Stop).unwrap();
            while stream.recv().await.is_some() {}
        };
        let ((), exit) = timeout(Duration::from_secs(3), async {
            tokio::join!(biased; owner, codex.terminal(&work, 80, 24, &mut rx, out))
        })
        .await?;
        assert_eq!(exit?, 1);
    }
    Ok(())
}

/// Run with a fresh, empty CODEX_HOME and no account credentials.
#[tokio::test]
#[ignore = "requires local Codex CLI with a native sandbox and an isolated CODEX_HOME"]
async fn codex_terminal_local_sandbox() -> Result<()> {
    let home = std::env::var_os("CODEX_HOME").expect("supply a fresh CODEX_HOME");
    ensure!(
        std::fs::read_dir(home)?.next().is_none(),
        "expected empty CODEX_HOME"
    );
    let dir = tempfile::tempdir()?;
    let work = dir.path().join("work");
    std::fs::create_dir(&work)?;
    let cwd = work.canonicalize()?;
    let codex = Codex("codex".into());
    let (tx, mut rx) = mpsc::channel(4);
    let (out, mut stream) = mpsc::channel(64);
    #[cfg(windows)]
    let command = b"echo READY>inside.txt & echo FORBIDDEN>..\\outside.txt & exit 17\r";
    #[cfg(not(windows))]
    let command = b"echo READY >inside.txt; echo FORBIDDEN >../outside.txt; exit 17\n";
    tx.try_send(TerminalControl::Resize {
        cols: 100,
        rows: 36,
    })?;
    tx.try_send(TerminalControl::Write(command.to_vec()))?;
    let exit = timeout(
        Duration::from_secs(45),
        codex.terminal(&cwd, 80, 24, &mut rx, out),
    )
    .await??;
    assert_eq!(exit, 17);
    assert!(stream.recv().await.is_some());
    assert_eq!(
        std::fs::read_to_string(work.join("inside.txt"))?.trim(),
        "READY"
    );
    assert!(!dir.path().join("outside.txt").exists());
    Ok(())
}
