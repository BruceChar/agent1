use super::*;
use tempfile::tempdir;

fn put(path: &Path, image: &Image) -> Result<()> {
    fs::create_dir_all(path.parent().context("无效临时路径")?)?;
    fs::write(path, &image.text)?;
    #[cfg(unix)]
    if image.executable {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

async fn combine(dir: &Path, edit: &Edit) -> Result<Content> {
    let mut result = edit.sources[0].clone();
    for (i, source) in edit.sources.iter().enumerate().skip(1) {
        if edit.sources[..i].contains(source) || &result == source {
            continue;
        }
        let (Some(left), Some(base), Some(right)) = (&result, &edit.before, source) else {
            anyhow::bail!("新增或删除冲突");
        };
        put(&dir.join("left"), left)?;
        put(&dir.join("base"), base)?;
        put(&dir.join("right"), right)?;
        // A positive merge-file exit code counts conflicts. Never use its marked output.
        let data = execute(dir, &["merge-file", "-p", "left", "base", "right"], false).await?;
        result = Some(Image {
            text: String::from_utf8(data)?,
            executable: if left.executable == base.executable {
                right.executable
            } else {
                left.executable
            },
        });
    }
    Ok(result)
}

impl Plan {
    // A repository may assign a content filter or a different checkout encoding.
    // Do not run a filter or accept a patch that cannot be reversed byte for byte.
    async fn unsupported_paths(&self) -> Result<Vec<String>> {
        let mut unsupported = vec![];
        let paths = self.edits.keys().map(String::as_str).collect::<Vec<_>>();
        for chunk in paths.chunks(32) {
            let mut index = vec!["ls-files", "--stage", "-z", "--"];
            index.extend_from_slice(chunk);
            let entries = git(&self.root, &index, false).await?;
            for entry in entries.split_terminator('\0') {
                let (details, name) = entry.split_once('\t').context("无效的 Git 索引")?;
                if !(details.starts_with("100644 ") || details.starts_with("100755 ")) {
                    unsupported.push(name.into());
                }
            }
            let mut attrs = vec![
                "check-attr",
                "-z",
                "filter",
                "working-tree-encoding",
                "ident",
                "eol",
                "--",
            ];
            attrs.extend_from_slice(chunk);
            let data = git(&self.root, &attrs, false).await?;
            let fields = data.split_terminator('\0').collect::<Vec<_>>();
            ensure!(fields.len() == chunk.len() * 12, "无法核对 Git 属性");
            for &[path, attr, value] in fields.as_chunks::<3>().0 {
                if !matches!((attr, value), (_, "unspecified" | "unset") | ("eol", "lf")) {
                    unsupported.push(path.into());
                }
            }
        }
        Ok(unsupported)
    }

    pub(super) async fn build_patch(&mut self) -> Result<()> {
        self.view.conflicts.extend(self.unsupported_paths().await?);
        self.edits.retain(|k, _| !self.view.conflicts.contains(k));
        let tmp = tempdir()?;
        let dir = tmp.path();
        let old = dir.join("old");
        let new = dir.join("new");
        fs::create_dir(&old)?;
        fs::create_dir(&new)?;
        for (name, edit) in &mut self.edits {
            match combine(dir, edit).await {
                Ok(content) => edit.after = content,
                Err(_) => {
                    self.view.conflicts.push(name.clone());
                    continue;
                }
            }
            if let Some(image) = &edit.before {
                put(&old.join(name), image)?;
            }
            if let Some(image) = &edit.after {
                put(&new.join(name), image)?;
            }
        }
        self.edits
            .retain(|k, e| !self.view.conflicts.contains(k) && e.before != e.after);
        self.view.conflicts.sort();
        self.view.conflicts.dedup();
        if self.edits.is_empty() {
            return Ok(());
        }
        // With --no-prefix the sole component stripped by apply is old/ or new/.
        let bytes = execute(
            dir,
            &[
                "-c",
                "core.autocrlf=false",
                "-c",
                "core.quotePath=false",
                "diff",
                "--no-index",
                "--no-prefix",
                "--no-color",
                "--no-renames",
                "--no-textconv",
                "--no-ext-diff",
                "--text",
                "--",
                "old",
                "new",
            ],
            true,
        )
        .await?;
        self.view.diff = String::from_utf8(bytes)?;
        ensure!(!self.view.diff.is_empty(), "无法生成差异");
        Ok(())
    }

    pub(crate) fn ready(&self) -> bool {
        !self.view.diff.is_empty() && self.view.conflicts.is_empty()
    }

    pub(crate) async fn apply(&self, reverse: bool) -> Result<Vec<String>> {
        ensure!(self.ready(), "请先处理冲突并选择有效改动");
        self.origin.check_target(&self.root).await?;
        if reverse {
            ensure!(
                self.unsupported_paths().await?.is_empty(),
                "文件属性已变化，请手动检查"
            );
        }
        let tmp = tempdir()?;
        let patch = tmp.path().join("changes.patch");
        fs::write(&patch, &self.view.diff)?;
        // Our patch is a diff of working-tree bytes, not of normalized blobs.
        let mut args = vec![
            "-c",
            "core.autocrlf=false",
            "apply",
            "--whitespace=nowarn",
            "-p1",
        ];
        if reverse {
            args.push("--reverse");
        }
        args.push(patch.to_str().context("临时路径编码无效")?);
        // Never accept caller-supplied patches. Recheck the index and file contents
        // after Git's dry run. No --3way, --index, --reject or forced checkout.
        let mut check = args.clone();
        check.insert(check.len() - 1, "--check");
        git(&self.root, &check, false)
            .await
            .context("Git 检查失败，未应用补丁")?;
        let staged = git(
            &self.root,
            &["diff", "--cached", "--name-only", "--no-renames", "-z"],
            false,
        )
        .await?;
        for (name, edit) in &self.edits {
            ensure!(!staged.split('\0').any(|f| f == name), "{name} 已暂存");
            let expected = if reverse { &edit.after } else { &edit.before };
            ensure!(&read(&self.root, name)? == expected, "{name} 内容已变化");
        }
        git(&self.root, &args, false)
            .await
            .context("Git 未能应用补丁，请检查原项目")?;
        Ok(self.edits.keys().cloned().collect())
    }
}
