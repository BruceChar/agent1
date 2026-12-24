//! Inline team controls live with the originating conversation.
use super::*;
use agent_one::{
    orchestration::{Action, Phase, Run, Step},
    team::{Goal, Stage},
};

const BLUE: u32 = 0x315ea8;

pub(super) fn phase_title(stage: Stage) -> &'static str {
    match stage {
        Stage::Plan => "拆解目标、分配任务",
        Stage::Work => "执行分工",
        Stage::Mail => "处理成员消息",
        Stage::Review => "复核各项结果",
        Stage::Verify => "独立验收",
        Stage::Final => "汇总交付报告",
    }
}

pub(super) fn progress(mut item: Div, i: usize, step: &Step, stage: Stage) -> Div {
    let Some(task) = &step.task else { return item };
    let active = step.state.active();
    let last = task.last_message().trim_start();
    let structured =
        last.starts_with('{') || last.starts_with("```json") || last.starts_with("```\n{");
    let control = matches!(stage, Stage::Plan | Stage::Review | Stage::Verify);
    let body = if (control && (!active || structured || last.starts_with('`')))
        || (stage == Stage::Work && structured)
    {
        task.commentary()
    } else {
        &task.answer
    };
    let mut preview = timeline::output_tail(body).to_owned();
    if stage == Stage::Work
        && structured
        && last.len() < 65536
        && let Ok(report) = serde_json::from_str::<serde_json::Value>(
            last.trim_matches('`').trim_start_matches("json").trim(),
        )
        && let Some(result) = report["answer"].as_str()
    {
        preview = timeline::output_tail(result).to_owned();
    }
    if !preview.is_empty() {
        item = item.child(
            div()
                .debug_selector(|| format!("team-stream-{i}"))
                .text_size(px(14.))
                .line_height(px(22.))
                .child(preview),
        );
    } else if active && task.activity.is_none() {
        let hint = if structured {
            "正在整理结果…"
        } else {
            "等待引擎返回内容…"
        };
        item = item.child(label(hint).text_color(rgb(BLUE)));
    }
    if let Some(a) = &task.activity {
        let state = match timeline::activity_status(&a.status) {
            "执行中" if !active => "未返回结果",
            state => state,
        };
        let detail = timeline::output_tail(&a.detail);
        let name = if a.title.is_empty() {
            "工具"
        } else {
            &a.title
        };
        let title = format!("{name}   ·   {state}");
        item = item.child(
            col()
                .debug_selector(|| format!("team-activity-{i}"))
                .rounded(px(7.))
                .bg(rgb(0xf5f6f9))
                .px_3()
                .py_1()
                .child(label(title).text_color(rgb(BLUE)))
                .when(!detail.is_empty(), |d| {
                    d.child(label(detail.to_owned()).text_color(rgb(INK)))
                }),
        );
    }
    item
}

#[derive(Default)]
pub(super) struct Inline {
    pub(super) review: review::Panel,
    report: Option<Run>,
    expanded: bool,
    provisioning: Option<String>,
}

impl Inline {
    pub(super) fn sync(&mut self, report: Option<Run>) {
        if self.report.as_ref().map(|r| &r.id) != report.as_ref().map(|r| &r.id) {
            self.expanded = false;
            self.review.switch_run();
        }
        self.report = report;
    }
    pub(super) fn leader(&self, sid: &str) -> bool {
        self.report
            .as_ref()
            .and_then(|r| r.team.as_ref())
            .is_some_and(|t| t.leader == sid)
    }
    pub(super) fn active(&self) -> Option<&Run> {
        self.report.as_ref().filter(|r| !r.state.finished())
    }
    pub(super) fn stage(&self, turn: &Turn) -> Option<Stage> {
        let team = self.report.as_ref()?.team.as_ref()?;
        Some(team.duties.get(turn.team_step?)?.stage)
    }
}

impl Desk {
    pub(super) fn team_input(&mut self, text: &str, cx: &mut Context<Self>) -> Option<Result<()>> {
        if let Some(goal) = text
            .strip_prefix("/team")
            .filter(|s| s.is_empty() || s.starts_with(char::is_whitespace))
        {
            return Some(self.begin_team(goal.trim(), None));
        }
        let Some(run) = self.collaboration.active() else {
            let route = agent_one::directives::Directives::parse(&self.state, text).ok()?;
            let new_goal = self.current.is_none()
                || self.current.is_some_and(|i| {
                    let t = &self.state.threads[i];
                    t.turns.is_empty()
                        || (self.collaboration.leader(&t.id)
                            && t.turns.last().is_some_and(|t| t.team_step.is_some()))
                });
            return (new_goal
                && self.model().engine == Engine::Codex
                && route.bot.unwrap_or(self.bot) == 0
                && route.mode.is_none())
            .then(|| {
                let previous = self
                    .collaboration
                    .report
                    .as_ref()
                    .filter(|r| r.state == Phase::Completed)
                    .and_then(|r| r.team.as_ref())
                    .map(|t| t.leader.clone());
                self.begin_team(text, previous)
            });
        };
        if !self
            .current
            .is_some_and(|i| self.collaboration.leader(&self.state.threads[i].id))
        {
            return Some(Err(anyhow::anyhow!("请在主会话补充要求。已保留这份草稿。")));
        }
        let rid = run.id.clone();
        Some((|| {
            ensure!(
                self.picked.is_empty() && self.explorer.refs.is_empty(),
                "追加说明仅支持文本，已保留草稿"
            );
            self.host.control_run(
                &rid,
                Action::Guide {
                    text: text.into(),
                    id: agent_one::store::id(),
                },
            )?;
            self.notice = "说明已送达，将用于后续回合".into();
            self.refresh(cx);
            Ok(())
        })())
    }

    fn begin_team(&mut self, goal: &str, previous: Option<String>) -> Result<()> {
        ensure!(!goal.is_empty(), "请在 /team 后输入目标");
        ensure!(self.model().engine == Engine::Codex, "请先选择 Codex");
        let project = self.host.add_project(&self.state.root)?;
        let choice = self
            .current
            .map(|_| self.model().inference())
            .or_else(|| self.state.chat_choice.clone());
        let goal = Goal {
            id: agent_one::store::id(),
            project,
            goal: goal.into(),
        };
        let refs = self.explorer.refs.clone();
        let picked = self.picked.clone();
        let run = if let Some(sid) = previous {
            self.host.team_followup(goal, choice, refs, picked, sid)?
        } else {
            self.host.team_from_chat(goal, choice, refs, picked)?
        };
        let team = run.team.context("主会话未创建")?;
        self.remember();
        self.explorer.refs.clear();
        self.picked.clear();
        self.show_archived = false;
        self.sync_view(Some(team.leader))?;
        self.history.scroll_to_bottom();
        Ok(())
    }

    pub(super) fn open_member(&mut self, sid: &str, w: &mut Window, cx: &mut Context<Self>) {
        if let Err(e) = self.sync_view(self.selected_id()) {
            self.notice = e.to_string();
            return;
        }
        if let Some(index) = self.state.threads.iter().position(|t| t.id == sid) {
            self.open(Some(index), w, cx);
        } else {
            self.notice = "找不到成员会话".into()
        }
    }

    pub(super) fn team_action(&mut self, rid: &str, action: Action, cx: &mut Context<Self>) {
        if let Err(e) = self.host.control_run(rid, action) {
            self.notice = e.to_string();
        }
        self.refresh(cx);
    }

    fn grant_member(&mut self, rid: String, attempt: String, cx: &mut Context<Self>) {
        if self.collaboration.provisioning.is_some() {
            return;
        }
        self.collaboration.provisioning = Some(attempt.clone());
        let host = self.host.clone();
        let dir = self.dir.clone();
        let task = tokio::spawn(async move { host.allow_worktree(&rid, &attempt, &dir).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await.map_err(anyhow::Error::from).and_then(|v| v);
            let _ = weak.update(cx, |s, cx| {
                s.collaboration.provisioning = None;
                if let Err(e) = result {
                    s.notice = format!("准备独立工作树失败 · {e:#}");
                }
                s.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn team_card(&self, sid: &str, cx: &Context<Self>) -> Option<Div> {
        let run = self.collaboration.report.as_ref()?;
        let team = run.team.as_ref()?;
        let mut card = col().w_full().flex_none().gap_2();
        if team.leader != sid {
            let leader = team.leader.clone();
            let assigned = run.steps.iter().any(|step| {
                step.worktree.is_some() && step.task.as_ref().is_some_and(|t| t.session == sid)
            });
            return Some(
                card.child(
                    row()
                        .child(btn(
                            "team-leader",
                            "返回主会话",
                            Some(I::ArrowLeft),
                            false,
                            cx,
                            move |s, w, cx| s.open_member(&leader, w, cx),
                        ))
                        .child(gap())
                        .when(assigned, |d| {
                            d.child(btn(
                                "pty-open",
                                "连接工作树终端",
                                None,
                                false,
                                cx,
                                Self::view_terminal,
                            ))
                        })
                        .child(btn(
                            "team-terminal",
                            "打开本地终端",
                            None,
                            false,
                            cx,
                            |s, _, _| {
                                if let Err(e) = open_terminal(&s.state.root) {
                                    s.notice = e.to_string();
                                }
                            },
                        )),
                ),
            );
        }
        let expanded = self.collaboration.expanded;
        if let Some(previous) = team.previous_leader.clone() {
            card = card.child(
                btn(
                    "team-previous",
                    "查看上次交付",
                    Some(I::ArrowLeft),
                    false,
                    cx,
                    move |s, w, cx| s.open_member(&previous, w, cx),
                )
                .mr_auto(),
            );
        }
        let mut head = format!("团队协作   ·   {}", runs::phase(run.state));
        let tasks = team
            .duties
            .iter()
            .enumerate()
            .filter(|(i, _)| team.current_work(*i));
        let total = tasks.clone().count();
        if total > 0 {
            let done = tasks
                .filter(|(i, _)| run.steps[*i].state == Phase::Completed)
                .count();
            head.push_str(&format!("   任务 {done}/{total}"));
        }
        let mut bar = row()
            .flex_wrap()
            .gap_1()
            .child(btn(
                "team-toggle",
                head,
                Some(if expanded {
                    I::ChevronDown
                } else {
                    I::ChevronRight
                }),
                false,
                cx,
                |s, _, _| s.collaboration.expanded = !s.collaboration.expanded,
            ))
            .child(gap());
        let rid = run.id.clone();
        bar = bar.child(btn(
            "team-board",
            "目标看板",
            None,
            false,
            cx,
            move |s, w, cx| s.open_goal_board(&rid, w, cx),
        ));
        if !run.state.finished() {
            let paused = run.paused;
            let rid = run.id.clone();
            bar = bar.child(btn(
                "team-pause",
                if paused { "继续" } else { "暂停" },
                None,
                false,
                cx,
                move |s, _, cx| {
                    s.team_action(
                        &rid,
                        if paused {
                            Action::Resume
                        } else {
                            Action::Pause
                        },
                        cx,
                    )
                },
            ));
            let rid = run.id.clone();
            bar = bar.child(btn(
                "team-stop",
                "停止",
                None,
                false,
                cx,
                move |s, _, cx| s.team_action(&rid, Action::Cancel, cx),
            ));
        }
        if run.state == Phase::Completed && (0..run.steps.len()).any(|i| team.reviewable(run, i)) {
            bar = bar.child(self.review_toggle(&run.id, cx));
        }
        card = card
            .child(
                div()
                    .ml_auto()
                    .max_w(relative(0.82))
                    .bg(rgb(0xeaf3fc))
                    .rounded(px(19.))
                    .px_4()
                    .py_2()
                    .child(run.steps[0].spec.prompt.clone()),
            )
            .child(bar);
        if let Some(audit) = team.last_audit() {
            let status = if audit.goal_passed {
                "独立验收通过"
            } else if let Some(reason) = &team.rejection {
                reason.as_str()
            } else if run.state.finished() {
                "验收未通过"
            } else {
                "初验未通过，已安排返工"
            };
            card =
                card.child(label(format!("{status}   ·   {}", audit.reason)).text_color(rgb(INK)));
        }
        if let Some(panel) = self.review_panel(&run.id, cx) {
            card = card.child(panel);
        }
        if !run.state.finished() {
            card = card.child(label(if run.paused {
                "已暂停派发。中断项需单独重试。"
            } else if team.verifying() {
                "独立验收期间暂不接受补充要求。可在目标看板查看进度。"
            } else if team.finalizing() && run.state.retryable() {
                "汇总未完成。重试汇总会保留已完成的任务。"
            } else if team.finalizing() {
                "正在汇总已完成的工作…"
            } else {
                "可以在输入框补充要求。已开始的回合会继续执行。"
            }));
        }
        for (i, (duty, step)) in team.duties.iter().zip(&run.steps).enumerate() {
            if !(expanded
                || !run.state.finished()
                    && (step.state.active()
                        || step.state == Phase::Ready
                        || (step.state == Phase::Completed && team.current_work(i))
                        || step.state.retryable()
                        || step.state == Phase::Review))
            {
                continue;
            }
            let agent = if let Some(old) = duty.rework_of {
                format!("#{i}  {}   ·   返工自 #{old}", duty.agent)
            } else if duty.stage == Stage::Work && !team.current_work(i) {
                format!("#{i}  {}   ·   已被返工替代", duty.agent)
            } else if !matches!(duty.stage, Stage::Work | Stage::Mail) {
                format!("#{i}  {}", phase_title(duty.stage))
            } else {
                format!("#{i}  {}", duty.agent)
            };
            let mut line = row()
                .gap_1()
                .child(
                    label(format!("{agent}   ·   {}", runs::phase(step.state)))
                        .min_w_0()
                        .text_color(rgb(if step.state.active() { BLUE } else { MUTED })),
                )
                .child(gap());
            if step.state.retryable() && !run.state.finished() {
                let rid = run.id.clone();
                let attempt = step.attempt.clone();
                line = line.child(btn(
                    format!("team-retry-{i}"),
                    "重试",
                    Some(I::Undo),
                    false,
                    cx,
                    move |s, _, cx| {
                        s.team_action(
                            &rid,
                            Action::Retry {
                                attempt: attempt.clone(),
                            },
                            cx,
                        )
                    },
                ));
            }
            if let Some(task) = &step.task
                && task.session != sid
            {
                let target = task.session.clone();
                line = line.child(btn(
                    format!("team-open-{i}"),
                    if step.state == Phase::Waiting {
                        "前往审批"
                    } else {
                        "查看会话"
                    },
                    Some(I::ChevronRight),
                    false,
                    cx,
                    move |s, w, cx| s.open_member(&target, w, cx),
                ));
            }
            let mut item = col()
                .px_3()
                .py_2()
                .gap_1()
                .border_l_2()
                .border_color(rgb(if step.state.active() { 0x82a8df } else { RULE }))
                .child(line);
            if matches!(duty.stage, Stage::Work | Stage::Mail) {
                item = item.child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(step.spec.prompt.clone()),
                );
            }
            if duty.stage == Stage::Work {
                let parents = step
                    .spec
                    .after
                    .iter()
                    .filter(|&&j| team.duties[j].stage == Stage::Work)
                    .map(|&j| {
                        let name = &team.duties[j].agent;
                        if step.state == Phase::Blocked {
                            format!("{name}（{}）", runs::phase(run.steps[j].state))
                        } else {
                            name.clone()
                        }
                    })
                    .collect::<Vec<_>>();
                if !parents.is_empty() {
                    item = item.child(
                        label(format!("前置任务   {}", parents.join("、")))
                            .debug_selector(|| format!("team-dependencies-{i}")),
                    );
                }
                if let Some(criteria) = &duty.acceptance {
                    item = item.child(
                        label(format!("验收条件   {criteria}"))
                            .debug_selector(|| format!("team-acceptance-{i}")),
                    );
                }
            }
            if duty.stage != Stage::Final {
                item = progress(item, i, step, duty.stage);
            }
            if let Some(task) = &step.task
                && duty.stage != Stage::Final
            {
                if expanded && duty.stage == Stage::Work && !task.outputs.is_empty() {
                    item = item.child(label(format!(
                        "检测到 {} 项文件变更   {}",
                        task.outputs.len(),
                        task.outputs
                            .iter()
                            .take(3)
                            .map(String::as_str)
                            .collect::<Vec<_>>()
                            .join("、")
                    )));
                }
                if let Some(member) = self.state.threads.iter().find(|t| t.id == task.session)
                    && member.root != self.state.root
                {
                    item = item.child(label(format!("独立工作树   {}", member.root.display())));
                }
                for (n, approval) in task.approvals.iter().enumerate() {
                    let title = approval["title"].as_str().unwrap_or_default();
                    let detail = approval["detail"].as_str().unwrap_or_default();
                    item = item
                        .child(label(title.to_owned()))
                        .child(div().text_size(px(13.)).child(detail.to_owned()))
                        .child(Self::approval_controls(
                            format!("team-approval-{i}-{n}"),
                            &task.session,
                            &task.request_id,
                            approval,
                            cx,
                        ));
                }
            }
            if let Some(e) = step
                .error
                .as_ref()
                .or_else(|| step.task.as_ref()?.error.as_ref())
            {
                item = item.child(label(e.clone()).text_color(rgb(0xa33b24)));
            }
            if step.state == Phase::Review {
                item = item.child(self.write_gate(run, i, cx));
            }
            card = card.child(item);
        }
        if expanded {
            for m in &team.mail {
                card = card.child(label(format!("{} → {}    {}", m.from, m.to, m.body)));
            }
        }
        for note in &team.notes {
            card = card.child(label(format!("补充要求   {}", note.text)).ml_auto());
        }
        Some(card)
    }

    fn write_gate(&self, run: &Run, i: usize, cx: &Context<Self>) -> Div {
        let attempt = run.steps[i].attempt.clone();
        let rid = run.id.clone();
        if self.collaboration.provisioning.as_ref() == Some(&attempt) {
            return label("正在准备独立工作树…");
        }
        let allow = {
            let rid = rid.clone();
            let attempt = attempt.clone();
            btn(
                format!("team-grant-{i}"),
                "允许本轮写入",
                None,
                false,
                cx,
                move |s, _, cx| s.grant_member(rid.clone(), attempt.clone(), cx),
            )
        };
        col()
            .gap_1()
            .child(label(
                "将使用独立 Git 工作树，新建时从 HEAD 开始。不会自动合并。",
            ))
            .child(
                row()
                    .gap_2()
                    .child(btn(
                        format!("team-readonly-{i}"),
                        "只读继续",
                        None,
                        true,
                        cx,
                        move |s, _, cx| {
                            s.team_action(
                                &rid,
                                Action::Resolve {
                                    attempt: attempt.clone(),
                                    decision: "仅允许只读".into(),
                                },
                                cx,
                            )
                        },
                    ))
                    .when(!run.paused, |d| d.child(allow)),
            )
    }
}

fn open_terminal(root: &std::path::Path) -> Result<()> {
    ensure!(root.is_dir(), "工作目录不存在");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let windows = std::env::var_os("SystemRoot").context("找不到 Windows 系统目录")?;
        std::process::Command::new(
            PathBuf::from(windows).join("System32/WindowsPowerShell/v1.0/powershell.exe"),
        )
        .creation_flags(0x00000010)
        .current_dir(root)
        .args(["-NoLogo", "-NoProfile", "-NoExit"])
        .spawn()?;
    }
    #[cfg(target_os = "macos")]
    {
        let mut child = std::process::Command::new("/usr/bin/open")
            .args(["-a", "Terminal"])
            .arg(root)
            .spawn()?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
    Ok(())
}
