use std::{path::Path, process::Stdio, time::Duration};

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use tokio::{io::AsyncReadExt, process::Command, time::timeout};

pub mod review;

#[derive(Serialize)]
pub struct Changes {
    pub branch: String,
    pub files: Vec<Change>,
}

#[derive(Serialize)]
pub struct Change {
    pub path: String,
    pub status: String,
}

async fn git(root: &Path, args: &[&str], no_index: bool) -> Result<String> {
    let out = execute(root, args, no_index).await?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

async fn execute(root: &Path, args: &[&str], allow_difference: bool) -> Result<Vec<u8>> {
    let mut command = Command::new("git");
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    let mut child = command
        .current_dir(root)
        .args([
            "--no-pager",
            "-c",
            "core.fsmonitor=false",
            "--literal-pathspecs",
        ])
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("无法启动 Git")?;
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut stdout = child.stdout.take().unwrap().take(2_000_001);
    let mut stderr = child.stderr.take().unwrap().take(65536);
    let status = timeout(Duration::from_secs(20), async {
        let (_, _, status) = tokio::try_join!(
            stdout.read_to_end(&mut out),
            stderr.read_to_end(&mut err),
            child.wait()
        )?;
        Ok::<_, std::io::Error>(status)
    })
    .await
    .context("Git 操作超时或输出过大")??;
    ensure!(out.len() <= 2_000_000, "Git 输出超过 2 MB，请在本地查看");
    if !(status.success() || allow_difference && status.code() == Some(1)) {
        bail!("{}", String::from_utf8_lossy(&err).trim());
    }
    Ok(out)
}

pub async fn changes(root: &Path) -> Result<Changes> {
    let prefix = git(root, &["rev-parse", "--show-prefix"], false).await?;
    let files = changed_files(root, prefix.trim_end_matches('\n')).await?;
    let branch = match git(root, &["symbolic-ref", "--short", "HEAD"], false).await {
        Ok(name) => name,
        Err(_) => git(root, &["rev-parse", "--short", "HEAD"], false).await?,
    };
    Ok(Changes {
        branch: branch.trim().into(),
        files,
    })
}

async fn changed_files(root: &Path, prefix: &str) -> Result<Vec<Change>> {
    let status = git(
        root,
        &[
            "status",
            "--porcelain=v1",
            "--no-renames",
            "--untracked-files=all",
            "-z",
            "--",
            ".",
        ],
        false,
    )
    .await?;
    let files = status
        .split_terminator('\0')
        .filter_map(|s| {
            let path = s.get(3..)?.strip_prefix(prefix)?;
            Some(Change {
                path: path.into(),
                status: s[..2].trim().into(),
            })
        })
        .collect();
    Ok(files)
}

pub async fn diff(root: &Path, path: &str) -> Result<String> {
    let changes = changes(root).await?;
    let change = changes
        .files
        .iter()
        .find(|f| f.path == path)
        .context("文件不在当前项目的变更列表中")?;
    let mut args = vec!["diff", "--no-color", "--no-textconv", "--no-ext-diff"];
    let local = format!("./{path}");
    if change.status == "??" {
        args.extend(["--no-index", "--", "/dev/null", &local]);
        return git(root, &args, true).await;
    }
    if git(root, &["rev-parse", "--verify", "HEAD"], false)
        .await
        .is_ok()
    {
        args.extend(["HEAD", "--", &local]);
        git(root, &args, false).await
    } else {
        let staged = git(
            root,
            &[
                "diff",
                "--cached",
                "--no-textconv",
                "--no-ext-diff",
                "--",
                &local,
            ],
            false,
        )
        .await?;
        args.extend(["--", &local]);
        Ok(staged + &git(root, &args, false).await?)
    }
}

pub(crate) async fn verify_worktree_root(root: &Path) -> Result<()> {
    let prefix = git(root, &["rev-parse", "--show-prefix"], false).await?;
    ensure!(
        prefix.trim_end_matches(['\n', '\r']).is_empty(),
        "请打开 Git 仓库根目录后再授权，避免把项目以外的文件带入工作树"
    );
    Ok(())
}

pub async fn worktree(root: &Path, target: &Path, branch: &str) -> Result<()> {
    ensure!(
        !branch.is_empty() && branch.len() <= 100 && !branch.starts_with('-'),
        "请输入有效分支名"
    );
    git(root, &["check-ref-format", "--branch", branch], false).await?;
    let target = target.to_str().context("无效的工作树路径")?;
    // Git for Windows rewrites verbatim paths to //?/C:/..., which fails on mkdir.
    // Keep the canonical spelling in SQLite and adapt only the Git argument.
    #[cfg(windows)]
    let unc;
    #[cfg(windows)]
    let target = if let Some(rest) = target.strip_prefix(r"\\?\UNC\") {
        unc = format!(r"\\{rest}");
        unc.as_str()
    } else {
        target.strip_prefix(r"\\?\").unwrap_or(target)
    };
    git(
        root,
        &[
            "-c",
            "core.hooksPath=/dev/null",
            "worktree",
            "add",
            "-b",
            branch,
            "--",
            target,
            "HEAD",
        ],
        false,
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[tokio::test]
    async fn diff_is_scoped_and_worktree_uses_head() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let repo = tmp.path().join("repo");
        let src = repo.join("src");
        fs::create_dir_all(&src)?;
        git(&repo, &["init", "-b", "main"], false).await?;
        // Keep this fixture independent of the user's checkout line-ending settings.
        git(&repo, &["config", "core.autocrlf", "false"], false).await?;
        let file = src.join("a [1].rs");
        fs::write(&file, "before\n")?;
        git(&repo, &["add", "."], false).await?;
        git(
            &repo,
            &[
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
                "commit",
                "-m",
                "fixture",
            ],
            false,
        )
        .await?;
        fs::write(&file, "after\n")?;
        fs::write(repo.join("outside"), "private\n")?;
        fs::write(src.join("新文件"), "untracked\n")?;
        let status = changes(&src).await?;
        assert_eq!(status.files.len(), 2);
        assert_eq!(status.branch, "main");
        assert!(diff(&src, "../outside").await.is_err());
        assert!(diff(&src, "a [1].rs").await?.contains("+after"));
        assert!(diff(&src, "新文件").await?.contains("+untracked"));
        let target = tmp.path().canonicalize()?.join("worktrees/isolated");
        assert!(worktree(&repo, &target, "--force").await.is_err());
        worktree(&repo, &target, "test/branch").await?;
        assert_eq!(fs::read_to_string(target.join("src/a [1].rs"))?, "before\n");
        assert_eq!(changes(&target).await?.branch, "test/branch");
        Ok(())
    }
}
