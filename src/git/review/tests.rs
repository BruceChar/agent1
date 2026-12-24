use super::*;
use crate::git::worktree;
use tempfile::TempDir;

const FILE: &str = "模块 [a].rs";
const BASE: &str = "alpha\none\ntwo\nthree\nfour\nfive\nomega\n";

struct Repo {
    _tmp: TempDir,
    root: PathBuf,
    members: Vec<Member>,
}
impl Repo {
    async fn new() -> Result<Self> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?.join("repo");
        fs::create_dir(&root)?;
        git(&root, &["init", "-b", "main"], false).await?;
        git(&root, &["config", "core.autocrlf", "false"], false).await?;
        fs::write(root.join(FILE), BASE)?;
        fs::write(root.join("remove me"), "unused\r\n")?;
        git(&root, &["add", "."], false).await?;
        git(
            &root,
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
        let mut members = Vec::new();
        for name in ["first", "second"] {
            let path = root.with_file_name(name);
            let origin = Origin::capture(&root, name).await?;
            worktree(&root, &path, name).await?;
            members.push(Member {
                agent: name.into(),
                attempt: name.into(),
                origin,
                path,
            });
        }
        Ok(Self {
            _tmp: tmp,
            root,
            members,
        })
    }
    async fn plan(&self, include: Option<&[Selection]>) -> Result<Plan> {
        prepare(self.root.clone(), "project".into(), &self.members, include).await
    }
}

#[tokio::test]
async fn integrates_compatible_edits_and_reverses_only_reviewed_files() -> Result<()> {
    let repo = Repo::new().await?;
    let a = &repo.members[0].path;
    let b = &repo.members[1].path;
    fs::write(a.join(FILE), BASE.replace("alpha", "start"))?;
    fs::write(b.join(FILE), BASE.replace("omega", "end"))?;
    for path in [a, b] {
        fs::create_dir(path.join("new dir"))?;
        fs::write(path.join("new dir/你好.txt"), "created\r\n")?;
    }
    fs::remove_file(a.join("remove me"))?;
    fs::write(repo.root.join("unrelated"), "keep me")?;
    git(&repo.root, &["add", "unrelated"], false).await?;
    let plan = repo.plan(None).await?;
    assert!(plan.ready(), "{:?}", plan.view);
    assert_eq!(plan.apply(false).await?.len(), 3);
    assert_eq!(
        fs::read_to_string(repo.root.join(FILE))?,
        BASE.replace("alpha", "start").replace("omega", "end")
    );
    assert!(!repo.root.join("remove me").exists());
    assert_eq!(
        fs::read_to_string(repo.root.join("new dir/你好.txt"))?,
        "created\r\n"
    );
    plan.apply(true).await?;
    assert!(!repo.root.join("new dir/你好.txt").exists());
    assert_eq!(fs::read_to_string(repo.root.join(FILE))?, BASE);
    assert_eq!(
        fs::read_to_string(repo.root.join("remove me"))?,
        "unused\r\n"
    );
    assert_eq!(
        git(&repo.root, &["diff", "--cached", "--name-only"], false)
            .await?
            .trim(),
        "unrelated"
    );
    Ok(())
}

#[tokio::test]
async fn overlapping_edits_block_the_batch_but_a_single_member_can_be_selected() -> Result<()> {
    let repo = Repo::new().await?;
    for m in &repo.members {
        fs::write(m.path.join(FILE), BASE.replace("alpha", &m.agent))?;
    }
    fs::write(repo.members[0].path.join("safe.txt"), "additional")?;
    let plan = repo.plan(None).await?;
    assert_eq!(plan.view.conflicts, [FILE]);
    assert!(plan.apply(false).await.is_err());
    assert!(!repo.root.join("safe.txt").exists());
    assert!(repo.plan(Some(&[])).await?.view.diff.is_empty());
    let one = Selection {
        attempt: "first".into(),
        path: FILE.into(),
    };
    assert!(repo.plan(Some(&[one.clone(), one.clone()])).await.is_err());
    let plan = repo.plan(Some(&[one])).await?;
    plan.apply(false).await?;
    assert_eq!(
        fs::read_to_string(repo.root.join(FILE))?,
        BASE.replace("alpha", "first")
    );
    assert!(!repo.root.join("safe.txt").exists());
    fs::write(repo.root.join(FILE), "user edit\n")?;
    assert!(plan.apply(true).await.is_err());
    assert!(!repo.plan(None).await?.ready());
    assert_eq!(fs::read_to_string(repo.root.join(FILE))?, "user edit\n");
    Ok(())
}

#[tokio::test]
async fn refuses_retargeted_branches_and_omits_sensitive_or_unsupported_files() -> Result<()> {
    let repo = Repo::new().await?;
    let dir = &repo.members[0].path;
    fs::write(dir.join("file.txt"), "allowed")?;
    for name in [".env", "credentials.json", "key.pem", "image.bin"] {
        fs::write(
            dir.join(name),
            if name == "image.bin" {
                "a\0b"
            } else {
                "excluded"
            },
        )?;
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(repo.root.join(FILE), dir.join("link.txt"))?;
    let plan = repo.plan(None).await?;
    assert_eq!(plan.view.choices.len(), 1);
    assert!(!plan.view.diff.contains("excluded"));
    git(&repo.root, &["checkout", "-b", "different"], false).await?;
    assert!(plan.apply(false).await.is_err());
    assert!(repo.plan(None).await.is_err());
    assert!(!repo.root.join("file.txt").exists());
    Ok(())
}

#[tokio::test]
async fn checkout_conversion_and_oversized_selections_cannot_be_applied() -> Result<()> {
    let repo = Repo::new().await?;
    let dir = &repo.members[0].path;
    fs::write(repo.root.join(".gitattributes"), "*.csv text eol=crlf\n")?;
    fs::write(dir.join("data.csv"), "text\n")?;
    let partial = repo.plan(None).await?;
    assert_eq!(partial.view.conflicts, ["data.csv"]);
    assert!(!partial.ready());
    for n in 1..=3 {
        fs::write(dir.join(format!("{n}.txt")), "x".repeat(510_000))?;
    }
    let too_big = repo.plan(None).await?;
    assert!(too_big.view.warning.is_some() && !too_big.ready());
    let single = repo
        .plan(Some(&[Selection {
            attempt: "first".into(),
            path: "1.txt".into(),
        }]))
        .await?;
    assert!(single.ready());
    Ok(())
}
