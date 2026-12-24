//! Worktree integration. Only the server can construct a plan or supply a patch.
use super::{changed_files, execute, git};
use crate::files;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

mod patch;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Origin {
    common: PathBuf,
    branch: String,
    head: String,
    member: String,
}

impl Origin {
    pub(crate) async fn capture(root: &Path, member: &str) -> Result<Self> {
        let info = String::from_utf8(
            execute(
                root,
                &[
                    "rev-parse",
                    "--path-format=absolute",
                    "--git-common-dir",
                    "--show-toplevel",
                    "HEAD",
                    "--abbrev-ref",
                    "HEAD",
                ],
                false,
            )
            .await?,
        )?;
        let lines = info.lines().collect::<Vec<_>>();
        let [common, top, head, branch] = lines.as_slice() else {
            anyhow::bail!("无法解析工作树信息");
        };
        ensure!(
            root.canonicalize()? == root && Path::new(top).canonicalize()? == root,
            "工作区路径已变化"
        );
        Ok(Self {
            common: Path::new(common).canonicalize()?,
            head: head.trim().into(),
            branch: branch.trim().into(),
            member: member.into(),
        })
    }
    pub(crate) async fn check_member(&self, path: &Path) -> Result<()> {
        let actual = Self::capture(path, &self.member).await?;
        ensure!(
            actual.common == self.common
                && actual.head == self.head
                && actual.branch == self.member,
            "成员工作树的仓库、分支或基准已变化，请手动检查"
        );
        Ok(())
    }
    async fn check_target(&self, root: &Path) -> Result<()> {
        ensure!(
            &Self::capture(root, &self.member).await? == self,
            "原项目分支或提交已变化，请手动检查"
        );
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Member {
    pub agent: String,
    pub attempt: String,
    pub path: PathBuf,
    pub origin: Origin,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub attempt: String,
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    #[serde(flatten)]
    pub file: Selection,
    pub agent: String,
    pub status: String,
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preview {
    pub id: String,
    pub project: String,
    pub branch: String,
    pub choices: Vec<Choice>,
    pub conflicts: Vec<String>,
    pub skipped: usize,
    pub warning: Option<String>,
    pub diff: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Receipt {
    pub id: String,
    pub files: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Image {
    text: String,
    executable: bool,
}

type Content = Option<Image>;

// Check the full chain even for creations/deletions, where files::resolve cannot
// canonicalize the leaf. Do not follow junctions or enter nested repositories.
fn read(root: &Path, name: &str) -> Result<Content> {
    let mut path = root.to_owned();
    let mut parts = name.split('/').peekable();
    let mut missing = false;
    while let Some(part) = parts.next() {
        ensure!(
            !part.is_empty()
                && !part.ends_with(['.', ' '])
                && files::allowed(part)
                && !part.chars().any(char::is_control)
                && !part.contains('\u{fffd}'),
            "不支持此路径"
        );
        path.push(part);
        if missing {
            continue;
        }
        let meta = match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                missing = true;
                continue;
            }
            other => other?,
        };
        ensure!(!files::link(&meta), "不支持链接");
        if parts.peek().is_some() {
            ensure!(
                meta.is_dir() && !path.join(".git").try_exists()?,
                "不支持嵌套仓库"
            );
            continue;
        }
        ensure!(
            meta.is_file() && meta.len() <= 512 * 1024,
            "仅支持 512 KiB 内的普通文本"
        );
        let text = fs::read_to_string(&path)?;
        ensure!(!text.contains('\0'), "不支持二进制文件");
        #[cfg(unix)]
        let executable = {
            use std::os::unix::fs::PermissionsExt;
            meta.permissions().mode() & 0o100 != 0
        };
        #[cfg(not(unix))]
        let executable = false;
        return Ok(Some(Image { text, executable }));
    }
    Ok(None)
}

#[derive(Debug, PartialEq, Eq)]
struct Edit {
    before: Content,
    sources: Vec<Content>,
    after: Content,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Plan {
    pub view: Preview,
    root: PathBuf,
    origin: Origin,
    edits: BTreeMap<String, Edit>,
}

pub(crate) async fn prepare(
    root: PathBuf,
    project: String,
    members: &[Member],
    include: Option<&[Selection]>,
) -> Result<Plan> {
    let origin = members
        .first()
        .context("没有已授权的工作树")?
        .origin
        .clone();
    origin.check_target(&root).await?;
    let dirty = changed_files(&root, "")
        .await?
        .into_iter()
        .map(|f| f.path.to_lowercase())
        .collect::<BTreeSet<_>>();
    let mut wanted = include.unwrap_or_default().iter().collect::<BTreeSet<_>>();
    ensure!(
        wanted.len() == include.unwrap_or_default().len(),
        "重复选择"
    );
    let mut edits = BTreeMap::<String, Edit>::new();
    let mut view = Preview {
        id: String::new(),
        project,
        branch: origin.branch.clone(),
        choices: vec![],
        conflicts: vec![],
        skipped: 0,
        warning: None,
        diff: String::new(),
    };
    let mut bytes = 0;
    let mut names = BTreeSet::new();
    for m in members {
        ensure!(
            m.origin.common == origin.common
                && m.origin.head == origin.head
                && m.origin.branch == origin.branch,
            "成员未基于同一项目版本工作"
        );
        m.origin.check_member(&m.path).await?;
        let files = changed_files(&m.path, "").await?;
        ensure!(
            files.len() + view.choices.len() + view.skipped <= 256,
            "候选过多，请先在工作树中整理改动"
        );
        for change in files {
            let name = change.path;
            let status = change.status;
            let (Ok(after), Ok(before)) = (read(&m.path, &name), read(&root, &name)) else {
                view.skipped += 1;
                continue;
            };
            if !matches!(status.as_str(), "??" | "M" | "MM" | "A" | "AM" | "D") {
                view.skipped += 1;
                continue;
            }
            let file = Selection {
                attempt: m.attempt.clone(),
                path: name.clone(),
            };
            let selected = include.is_none() || wanted.remove(&file);
            view.choices.push(Choice {
                file,
                agent: m.agent.clone(),
                status: status.clone(),
                selected,
            });
            if !selected {
                continue;
            }
            let new = matches!(status.as_str(), "??" | "A" | "AM");
            let key = name.to_lowercase();
            if dirty.contains(&key)
                || new != before.is_none()
                || (status == "D") != after.is_none()
                || (!edits.contains_key(&name) && !names.insert(key))
            {
                view.conflicts.push(name);
                continue;
            }
            bytes += [&before, &after]
                .into_iter()
                .flatten()
                .map(|s| s.text.len())
                .sum::<usize>();
            if bytes > 1_500_000 {
                view.warning = Some("所选文本超过 1.5 MB，请取消部分选择".into());
                continue;
            }
            edits
                .entry(name)
                .or_insert_with(|| Edit {
                    before,
                    sources: vec![],
                    after: None,
                })
                .sources
                .push(after);
        }
    }
    ensure!(wanted.is_empty(), "选择已失效，请刷新改动");
    let mut plan = Plan {
        view,
        root,
        origin,
        edits,
    };
    if plan.view.warning.is_none() {
        plan.build_patch().await?;
    }
    Ok(plan)
}

#[cfg(test)]
mod tests;
