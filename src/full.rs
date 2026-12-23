//! Bridge to the pinned desktop distribution. Only a user-selected path crosses over.
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    process::Command,
    time::{sleep, timeout},
};

#[derive(Clone)]
pub(crate) struct FullWorkbench {
    app: PathBuf,
    cli: PathBuf,
    profile: PathBuf,
}

// Electron and Git for Windows expect ordinary drive/UNC paths, not Rust's verbatim form.
fn external_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    if let Some(name) = path.to_str() {
        if let Some(unc) = name.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{unc}"));
        }
        if let Some(drive) = name.strip_prefix(r"\\?\") {
            return PathBuf::from(drive);
        }
    }
    path.to_owned()
}

impl FullWorkbench {
    pub(crate) fn discover(data: &Path) -> Result<Self> {
        let exe = env::current_exe()?;
        let parent = exe.parent().context("无法定位 Agent One")?;
        #[cfg(target_os = "macos")]
        let parent = if parent.ends_with("Contents/MacOS") {
            parent.ancestors().nth(3).context("应用包路径无效")?
        } else {
            parent
        };
        Self::at(parent, data)
    }

    fn at(parent: &Path, data: &Path) -> Result<Self> {
        let parent = external_path(parent);
        #[cfg(target_os = "macos")]
        let (app, resources) = (
            parent.join("Orca.app/Contents/MacOS/Orca"),
            parent.join("Orca.app/Contents/Resources"),
        );
        #[cfg(not(target_os = "macos"))]
        let (app, resources) = (parent.join("Orca/Orca.exe"), parent.join("Orca/resources"));
        let cli = resources.join(if cfg!(target_os = "macos") {
            "bin/orca"
        } else {
            "bin/orca.exe"
        });
        ensure!(
            app.is_file() && cli.is_file(),
            "缺少完整工作台组件，请解压整个试用包"
        );
        let manifest = resources.join("app.asar.unpacked/out/package.json");
        let contents: Value =
            serde_json::from_slice(&fs::read(manifest).context("找不到完整工作台版本信息")?)?;
        ensure!(
            contents["version"] == "1.4.320",
            "完整工作台版本不匹配，请使用 1.4.320 试用包"
        );
        Ok(Self {
            app,
            cli,
            profile: external_path(data).join("full-workbench"),
        })
    }

    fn command(&self, bin: &Path) -> Command {
        let mut cmd = Command::new(bin);
        for (key, _) in env::vars_os() {
            let name = key.to_string_lossy().to_ascii_uppercase();
            if (name.starts_with("ORCA_") && name != "ORCA_BACKGROUND_LAUNCH")
                || name == "ELECTRON_RUN_AS_NODE"
            {
                cmd.env_remove(key);
            }
        }
        cmd.env("ORCA_USER_DATA_PATH", &self.profile)
            .env(
                "ORCA_CLI_INSTALL_PATH",
                self.profile.join("bin").join("orca"),
            )
            .current_dir(&self.profile)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        cmd.creation_flags(0x08000000);
        cmd
    }

    async fn invoke(&self, args: &[&str]) -> Result<Value> {
        let output = timeout(
            Duration::from_secs(12),
            self.command(&self.cli)
                .args(args)
                .arg("--json")
                .kill_on_drop(true)
                .stdout(Stdio::piped())
                .output(),
        )
        .await
        .context("完整工作台响应超时")??;
        let result: Value =
            serde_json::from_slice(&output.stdout).context("完整工作台没有返回有效状态")?;
        ensure!(
            output.status.success() && result["ok"] == true,
            "完整工作台拒绝请求 · {}",
            result["error"]["message"]
                .as_str()
                .unwrap_or("请检查完整工作台的状态")
        );
        Ok(result)
    }

    pub(crate) async fn launch(self, project: Option<&Path>) -> Result<()> {
        let project = project
            .map(|p| p.canonicalize().context("项目目录不存在"))
            .transpose()?;
        ensure!(
            project.as_ref().is_none_or(|p| p.is_dir()),
            "请选择项目目录"
        );
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.recursive(true).create(&self.profile)?;
        let mut profile_arg = std::ffi::OsString::from("--user-data-dir=");
        profile_arg.push(&self.profile);
        let mut app = self
            .command(&self.app)
            .arg(profile_arg)
            .spawn()
            .context("启动完整工作台失败")?;
        tokio::spawn(async move {
            let _ = app.wait().await;
        });
        let Some(root) = project else { return Ok(()) };
        timeout(Duration::from_secs(45), async {
            loop {
                if let Ok(status) = self.invoke(&["status"]).await
                    && status["result"]["app"]["running"] == true
                {
                    break;
                }
                sleep(Duration::from_millis(750)).await;
            }
        })
        .await
        .context("完整工作台尚未就绪，可稍后再试")?;
        let kind = if root.join(".git").exists() {
            "git"
        } else {
            "folder"
        };
        let path = external_path(&root);
        self.invoke(&[
            "repo",
            "add",
            "--kind",
            kind,
            "--path",
            path.to_str().context("项目路径不是 UTF-8")?,
        ])
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incomplete_or_mismatched_bundle_never_falls_back_to_a_system_install() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        assert!(FullWorkbench::at(root, root).is_err());
        let (app, cli, manifest) = if cfg!(target_os = "macos") {
            (
                "Orca.app/Contents/MacOS/Orca",
                "Orca.app/Contents/Resources/bin/orca",
                "Orca.app/Contents/Resources/app.asar.unpacked/out/package.json",
            )
        } else {
            (
                "Orca/Orca.exe",
                "Orca/resources/bin/orca.exe",
                "Orca/resources/app.asar.unpacked/out/package.json",
            )
        };
        for file in [app, cli, manifest] {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(path, b"{}")?;
        }
        assert!(FullWorkbench::at(root, root).is_err());
        fs::write(root.join(manifest), br#"{"version":"1.4.320"}"#)?;
        let full = FullWorkbench::at(root, root)?;
        assert_eq!(full.profile, external_path(root).join("full-workbench"));
        assert!(!full.profile.exists());
        Ok(())
    }
}
