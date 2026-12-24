use super::*;
use crate::{
    scheduler::{Pending, Receipt, State, Task, WaitResult, validate_id},
    store::Admission,
};
use std::path::PathBuf;

struct Submission {
    item: String,
    text: String,
    refs: Vec<String>,
    picked: Option<Vec<PathBuf>>,
}

impl Workbench {
    pub fn submit(self: &Arc<Self>, sid: String, text: String) -> Result<()> {
        self.submit_input(sid, text, vec![])
    }
    pub fn submit_input(
        self: &Arc<Self>,
        sid: String,
        text: String,
        refs: Vec<String>,
    ) -> Result<()> {
        self.dispatch(
            sid,
            Submission {
                item: id(),
                text,
                refs,
                picked: None,
            },
            false,
        )
        .map(|_| ())
    }
    pub fn submit_composed(
        self: &Arc<Self>,
        sid: String,
        text: String,
        refs: Vec<String>,
        picked: Vec<PathBuf>,
    ) -> Result<Receipt> {
        self.dispatch(
            sid,
            Submission {
                item: id(),
                text,
                refs,
                picked: Some(picked),
            },
            true,
        )
    }
    pub fn send(
        self: &Arc<Self>,
        sid: String,
        text: String,
        request_id: Option<String>,
    ) -> Result<Receipt> {
        let item = request_id.unwrap_or_else(id);
        validate_id(&item)?;
        self.dispatch(
            sid,
            Submission {
                item,
                text,
                refs: vec![],
                picked: None,
            },
            true,
        )
    }
    fn dispatch(self: &Arc<Self>, sid: String, job: Submission, queue: bool) -> Result<Receipt> {
        ensure!(
            !job.text.trim().is_empty() && job.text.len() <= 128 * 1024,
            "请输入有效任务（最多 128 KiB）"
        );
        let mut inner = self.inner.lock().unwrap();
        if let Some(receipt) = inner.store.replay(&sid, &job.item, &job.text)? {
            return Ok(receipt);
        }
        inner.store.check_team_idle(&sid)?;
        let busy = inner.running.contains_key(&sid);
        let receipt = Receipt::new(&sid, job.item.clone(), busy);
        let composed = job.picked.is_some();
        if busy {
            ensure!(queue, "会话正在执行");
            ensure!(
                job.refs.is_empty() && job.picked.as_ref().is_none_or(Vec::is_empty),
                "附件请在会话空闲时发送"
            );
            if composed {
                crate::directives::Directives::parse(&inner.store.settings()?, &job.text)?;
            }
            inner.store.enqueue(&sid, &job.item, &job.text, composed)?;
            self.notify();
        } else {
            ensure!(!inner.store.has_queue(&sid)?, "请先继续或移除已暂停的任务");
            self.start(
                &mut inner,
                sid,
                job,
                if composed {
                    Admission::Composed
                } else {
                    Admission::Direct
                },
            )?;
        }
        Ok(receipt)
    }

    pub fn task(&self, sid: &str, key: &str) -> Result<Task> {
        self.inner.lock().unwrap().store.task(sid, key)
    }

    pub async fn wait_request(
        &self,
        sid: &str,
        key: &str,
        duration: Duration,
    ) -> Result<WaitResult> {
        let mut revision = self.revision.subscribe();
        let deadline = tokio::time::Instant::now() + duration.min(Duration::from_secs(30));
        loop {
            revision.borrow_and_update();
            {
                let inner = self.inner.lock().unwrap();
                let state = inner.store.task_state(sid, key)?;
                if !matches!(state, State::Running | State::Queued)
                    || tokio::time::Instant::now() >= deadline
                {
                    return Ok(WaitResult::new(inner.store.task(sid, key)?));
                }
            }
            if tokio::time::timeout_at(deadline, revision.changed())
                .await
                .is_err()
            {
                return Ok(WaitResult::new(self.task(sid, key)?));
            }
        }
    }

    pub fn remove_queued(&self, sid: &str, key: &str) -> Result<()> {
        self.inner.lock().unwrap().store.cancel_queued(sid, key)?;
        self.notify();
        Ok(())
    }
    pub fn resume_queue(self: &Arc<Self>, sid: &str, key: &str) -> Result<()> {
        let mut inner = self.inner.lock().unwrap();
        ensure!(!inner.running.contains_key(sid), "会话正在执行");
        self.advance(&mut inner, sid, Some(key))
    }
    // The completed turn and the next admission share one lock. A new send cannot overtake the head.
    fn advance(self: &Arc<Self>, inner: &mut Inner, sid: &str, resume: Option<&str>) -> Result<()> {
        let Some(Pending {
            request_id,
            text,
            paused,
            composed,
            ..
        }) = inner.store.queue(sid)?.into_iter().next()
        else {
            ensure!(resume.is_none(), "队列为空");
            return Ok(());
        };
        if let Some(key) = resume {
            ensure!(paused && key == request_id, "队首任务已变更或未暂停");
        } else if paused {
            return Ok(());
        }
        let job = Submission {
            item: request_id,
            text,
            refs: vec![],
            picked: composed.then(Vec::new),
        };
        self.start(inner, sid.to_owned(), job, Admission::Queued)
    }

    pub(super) fn start_planner(
        self: &Arc<Self>,
        inner: &mut Inner,
        run: &crate::orchestration::Run,
        team: &crate::team::Team,
        refs: Vec<String>,
        picked: Vec<PathBuf>,
    ) -> Result<()> {
        let step = &run.steps[0];
        let context = teams::team_prompt(&inner.store, run, team, 0, false)?;
        self.start(
            inner,
            team.leader.clone(),
            Submission {
                item: id(),
                text: step.spec.prompt.clone(),
                refs,
                picked: Some(picked),
            },
            Admission::Team {
                run: run.id.clone(),
                attempt: step.attempt.clone(),
                context,
                writable: false,
            },
        )
    }

    pub(super) fn start_step(
        self: &Arc<Self>,
        inner: &mut Inner,
        sid: String,
        text: String,
        source: Admission,
    ) -> Result<()> {
        self.start(
            inner,
            sid,
            Submission {
                item: id(),
                text,
                refs: vec![],
                picked: matches!(source, Admission::Run { .. }).then(Vec::new),
            },
            source,
        )
    }

    fn start(
        self: &Arc<Self>,
        inner: &mut Inner,
        sid: String,
        job: Submission,
        source: Admission,
    ) -> Result<()> {
        let Submission {
            item,
            text,
            mut refs,
            picked,
        } = job;
        let (tx, mut rx) = mpsc::channel(16);
        let (adapter, mut opts) = inner.store.session(&sid)?;
        let profile = inner.store.profile(&sid)?;
        opts.provider = profile.as_ref().and_then(|p| p.model.provider.clone());
        let effort = profile.as_ref().and_then(|p| p.model.effort.clone());
        let mut prefix = String::new();
        let settings = inner.store.settings()?;
        let controls = if picked.is_some() {
            crate::directives::Directives::parse(&settings, &text)?
        } else {
            Default::default()
        };
        let prompt = if matches!(source, Admission::Team { .. }) {
            ""
        } else if picked.is_some() {
            &controls.prompt
        } else {
            &text
        };
        let picked = picked.unwrap_or_default();
        let narrow = controls.read_only() && profile.as_ref().is_none_or(|p| p.model.writable);
        let (run, context) = match &source {
            Admission::Run { run, context, .. } | Admission::Team { run, context, .. } => {
                (Some(run.clone()), context.as_str())
            }
            _ => (None, ""),
        };
        let mut reusable = run.is_none();
        let mut read_only = false;
        let track = adapter != "http" && (profile.is_some() || !refs.is_empty());
        let root = opts.cwd.clone();
        let data = files::prepare_picked(&root, &refs, &picked, adapter == "codex")?;
        refs.extend(
            picked
                .iter()
                .filter_map(|f| f.file_name())
                .map(|n| format!("外部文件:{}", n.to_string_lossy())),
        );
        let adapter: Arc<dyn Adapter> = if let Some(mut p) = profile {
            ensure!(p.model.adapter() == adapter, "会话配置与引擎不匹配");
            if let Admission::Team { writable, .. } = &source {
                ensure!(p.model.engine == Engine::Codex, "团队会话需要 Codex");
                p.model.writable = *writable;
            }
            if narrow {
                ensure!(
                    p.model.engine != Engine::Acp,
                    "ACP 无法保证只读模式，请切换到 Codex"
                );
                p.model.writable = false;
            }
            read_only = !p.model.writable;
            let instructions = if matches!(source, Admission::Team { .. }) {
                teams::explicit_instructions(settings, &controls)?
            } else {
                controls.instructions(&settings, p.bot)?
            };
            if matches!(p.model.engine, Engine::Dsh | Engine::Http) {
                reusable = false;
                let mut history = vec![json!({"role":"system","content":instructions})];
                history.extend(inner.store.history(&sid)?);
                Arc::new(Extra {
                    model: p.model,
                    history,
                })
            } else {
                prefix = format!("{instructions}\n\n用户请求\n");
                if p.model.engine == Engine::Codex {
                    self.codex(&p.model.bin)?
                } else {
                    self.adapter(&adapter)?
                }
            }
        } else {
            if controls.bot.is_some() || controls.mode.is_some() || !controls.skills.is_empty() {
                prefix = format!("{}\n\n用户请求\n", controls.instructions(&settings, 0)?);
                read_only = controls.read_only();
            }
            self.adapter(&adapter)?
        };
        let input = Input {
            request_id: item.clone(),
            model: opts.model.clone(),
            effort,
            text: format!("{prefix}{prompt}{context}{}", data.text),
            images: data.images,
            read_only,
        };
        let text = if context.is_empty() || matches!(source, Admission::Team { .. }) {
            text
        } else {
            format!("{text}{context}")
        };
        inner
            .store
            .begin_request(&sid, &item, &text, &refs, source)?;
        inner.running.insert(
            sid.clone(),
            Active {
                key: item.clone(),
                control: tx,
            },
        );
        // A live writable Codex session cannot be narrowed by just changing
        // its prompt. Resume in a fresh sandbox for this single read-only turn.
        let mut session = inner.idle.remove(&sid);
        if narrow {
            session = None;
            reusable = false;
        }
        self.notify();

        let host = self.clone();
        tokio::spawn(async move {
            let before = if track {
                let dir = root.clone();
                tokio::task::spawn_blocking(move || files::snapshot(&dir))
                    .await
                    .ok()
            } else {
                None
            };
            let result = host
                .run(&sid, input, adapter, opts, &mut session, &mut rx)
                .await;
            if let Some(before) = before
                && let Ok(paths) = tokio::task::spawn_blocking(move || {
                    files::changes(&before, files::snapshot(&root))
                })
                .await
                && !paths.is_empty()
                && let Err(e) = host.add_outputs(&sid, &item, &paths)
            {
                eprintln!("记录文件变更失败 {e}");
            }
            let mut inner = host.inner.lock().unwrap();
            let saved = inner.store.finish(&sid, &result);
            inner.running.remove(&sid);
            if let Err(e) = saved {
                eprintln!("保存回合失败 {e}");
            } else if matches!(result, Ok(Outcome::Completed)) {
                if reusable && let Some(conn) = session {
                    inner.idle.insert(sid.clone(), conn);
                }
                if let Err(err) = host.advance(&mut inner, &sid, None)
                    && let Err(e) = inner.store.pause_queue(&sid, &format!("{err:#}"))
                {
                    eprintln!("保存队列暂停状态失败 {e}");
                }
            }
            if let Some(run) = run
                && let Err(e) = host.drive_run(&mut inner, &run)
            {
                eprintln!("继续任务组失败 {e}");
            }
            host.notify();
        });
        Ok(())
    }
}
