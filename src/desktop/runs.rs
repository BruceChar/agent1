//! Native project board. No web service is needed to create, follow or resume a run.
use super::*;
use agent_one::orchestration::{Action, Phase, Plan, Run, Step, StepSpec, Summary};
mod goals;

pub(super) struct Board {
    project: String,
    tasks: Entity<InputState>,
    summary: Entity<InputState>,
    decision: Entity<InputState>,
    review: bool,
    parallel: usize,
    report: Option<Run>,
    recent: Vec<Summary>,
}

impl Board {
    pub(super) fn selected(&self) -> &str {
        self.report.as_ref().map_or("", |r| &r.id)
    }
    fn new(project: String, w: &mut Window, cx: &mut Context<Desk>) -> Self {
        Self {
            project,
            tasks: field("", "每行一个任务，可以用 @Bot、/模式、$技能", 4, w, cx),
            summary: field(
                "对照各项结果，列出共识、分歧和待验证的问题。",
                "留空时只执行分工",
                1,
                w,
                cx,
            ),
            decision: field("", "可填写确认意见", 1, w, cx),
            parallel: 2,
            review: true,
            report: None,
            recent: vec![],
        }
    }

    fn plan(&self, cx: &App) -> Result<Plan> {
        let mut steps = self
            .tasks
            .read(cx)
            .value()
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|prompt| StepSpec {
                prompt: prompt.to_owned(),
                after: vec![],
                gate: None,
            })
            .collect::<Vec<_>>();
        ensure!(!steps.is_empty(), "请先输入要分配的任务");
        let summary = self.summary.read(cx).value();
        if !summary.trim().is_empty() {
            steps.push(StepSpec {
                prompt: summary.trim().to_owned(),
                after: (0..steps.len()).collect(),
                gate: self.review.then(|| "将以上结果交给汇总会话？".into()),
            });
        }
        Ok(Plan {
            id: agent_one::store::id(),
            project: self.project.clone(),
            parallel: self.parallel,
            steps,
        })
    }
}

pub(super) fn phase(p: Phase) -> &'static str {
    match p {
        Phase::Blocked => "等待前置任务",
        Phase::Ready => "排队中",
        Phase::Running => "执行中",
        Phase::Waiting => "等待工具审批",
        Phase::Review => "等待确认",
        Phase::Completed => "已完成",
        Phase::Rejected => "验收未通过",
        Phase::Failed => "执行失败",
        Phase::Interrupted => "已中断",
        Phase::Paused => "派发已暂停",
        Phase::Cancelling => "正在停止",
        Phase::Cancelled => "已停止",
    }
}

impl Desk {
    pub(super) fn open_goal_board(&mut self, rid: &str, w: &mut Window, cx: &mut Context<Self>) {
        match self.host.run_report(rid) {
            Ok(run) if run.team.is_some() => {
                if self.board.as_ref().is_none_or(|b| b.project != run.project) {
                    self.board = Some(Board::new(run.project.clone(), w, cx));
                }
                self.go(Page::Runs);
                self.update_board(Ok(run), w, cx);
            }
            Ok(_) => self.notice = "该记录不是团队目标".into(),
            Err(e) => self.notice = e.to_string(),
        }
    }
    pub(super) fn open_runs(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let project = match self.host.add_project(&self.state.root) {
            Ok(p) => p,
            Err(e) => {
                self.notice = e.to_string();
                return;
            }
        };
        if self.board.as_ref().is_none_or(|b| b.project != project) {
            self.board = Some(Board::new(project, w, cx));
        }
        self.go(Page::Runs);
        if let Err(e) = self.refresh_run() {
            self.notice = e.to_string();
        }
    }

    pub(super) fn refresh_run(&mut self) -> Result<()> {
        if let Some(board) = &mut self.board {
            if let Some(run) = &board.report {
                board.report = Some(self.host.run_report(&run.id)?);
            } else {
                board.recent = self.host.recent_runs(&board.project)?;
            }
        }
        Ok(())
    }

    fn update_board(&mut self, result: Result<Run>, w: &mut Window, cx: &mut Context<Self>) {
        match result {
            Ok(run) => {
                if let Some(board) = &mut self.board {
                    board.report = Some(run);
                    board.decision.update(cx, |d, cx| d.set_value("", w, cx));
                }
            }
            Err(e) => self.notice = format!("{e:#}"),
        }
    }

    fn run_action(&mut self, action: Action, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(run) = self.board.as_ref().and_then(|b| b.report.as_ref()) {
            self.update_board(self.host.control_run(&run.id, action), w, cx);
        }
    }

    pub(super) fn run_page(&self, content: Div, cx: &mut Context<Self>) -> Div {
        let Some(board) = &self.board else {
            return content;
        };
        let folder = self
            .state
            .root
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let title = row()
            .gap_3()
            .child(heading("并行任务"))
            .child(label(format!("{folder}   /   Codex · 只读")));
        if let Some(run) = &board.report {
            let back = btn(
                "run-list",
                "全部任务",
                Some(I::ArrowLeft),
                false,
                cx,
                |s, w, cx| {
                    if let Some(b) = &mut s.board {
                        b.report = None;
                    }
                    s.open_runs(w, cx)
                },
            );
            if let Some(team) = &run.team {
                return self.goal_page(content, run, team, back, cx);
            }
            return self.run_progress(
                content.child(title.child(gap()).child(back)),
                run,
                board,
                cx,
            );
        }
        let example = btn(
            "run-example",
            "填入示例",
            None,
            false,
            cx,
            |s, w, cx| {
                if let Some(b) = &s.board {
                    if b.tasks.read(cx).value().trim().is_empty() {
                        let sample =
                            "/plan 梳理项目结构和关键入口\n/review 检查现有测试未覆盖的风险";
                        b.tasks.update(cx, |t, cx| t.set_value(sample, w, cx));
                    } else {
                        s.notice = "请先清空分工内容，以免覆盖草稿".into();
                    }
                }
            },
        );
        let mut page = content
            .child(title.mb_3())
            .child(row().child("任务分工").child(gap()).child(example))
            .child(Input::new(&board.tasks))
            .child(label(
                "每行单独开一个会话。支持 @Bot、/模式 和 $技能，最多共 16 步。",
            ))
            .child(div().mt_3().child("汇总要求"))
            .child(Input::new(&board.summary))
            .child(label("留空即跳过汇总。汇总会话只接收各分工本轮的回答。"))
            .child(
                row()
                    .mt_2()
                    .gap_2()
                    .child(btn(
                        "run-parallel",
                        format!("并发 {}", board.parallel),
                        Some(I::ChevronsUpDown),
                        false,
                        cx,
                        |s, _, _| {
                            if let Some(b) = &mut s.board {
                                b.parallel = b.parallel % 4 + 1;
                            }
                        },
                    ))
                    .child(btn(
                        "run-review",
                        "汇总前确认",
                        board.review.then_some(I::Check),
                        board.review,
                        cx,
                        |s, _, _| {
                            if let Some(b) = &mut s.board {
                                b.review = !b.review;
                            }
                        },
                    ))
                    .child(gap())
                    .child(solid(btn(
                        "run-launch",
                        "开始任务",
                        Some(I::ArrowUp),
                        false,
                        cx,
                        |s, w, cx| {
                            if let Some(b) = &s.board {
                                let result = b.plan(cx).and_then(|p| s.host.launch_run(p));
                                s.update_board(result, w, cx);
                            }
                        },
                    ))),
            );
        if !board.recent.is_empty() {
            page = page.child(
                label("最近任务")
                    .mt_6()
                    .pt_4()
                    .border_t_1()
                    .border_color(rgb(RULE)),
            );
        }
        for (i, r) in board.recent.iter().enumerate() {
            let rid = r.id.clone();
            page = page.child(
                btn(
                    format!("recent-run-{i}"),
                    if r.is_team {
                        format!("目标   ·   {}", r.title)
                    } else {
                        r.title.clone()
                    },
                    Some(I::ChevronRight),
                    false,
                    cx,
                    move |s, w, cx| s.update_board(s.host.run_report(&rid), w, cx),
                )
                .w_full()
                .overflow_hidden(),
            );
        }
        page
    }

    fn run_progress(&self, content: Div, run: &Run, board: &Board, cx: &mut Context<Self>) -> Div {
        let done = run
            .steps
            .iter()
            .filter(|s| s.state == Phase::Completed)
            .count();
        let mut bar = row()
            .gap_2()
            .child(label(format!(
                "{}    {done} / {}    并发 {}",
                phase(run.state),
                run.steps.len(),
                run.parallel
            )))
            .child(gap());
        if !run.state.finished() {
            let paused = run.paused;
            bar = bar
                .child(btn(
                    "run-pause",
                    if paused {
                        "继续派发"
                    } else {
                        "暂停派发"
                    },
                    None,
                    false,
                    cx,
                    move |s, w, cx| {
                        s.run_action(
                            if paused {
                                Action::Resume
                            } else {
                                Action::Pause
                            },
                            w,
                            cx,
                        )
                    },
                ))
                .child(btn(
                    "run-stop",
                    "停止全部",
                    None,
                    false,
                    cx,
                    |s, w, cx| s.run_action(Action::Cancel, w, cx),
                ));
        }
        let mut page = content.child(bar);
        if run.paused {
            page = page.child(label(
                "已暂停派发。已启动的任务继续执行，中断的步骤需手动重试。",
            ));
        }
        for (i, step) in run.steps.iter().enumerate() {
            page = page.child(self.step_row(i, step, run.state.finished(), cx));
            if step.state == Phase::Review && !run.state.finished() {
                let attempt = step.attempt.clone();
                page = page
                    .child(label(step.spec.gate.clone().unwrap_or_default()))
                    .child(
                        row()
                            .gap_2()
                            .child(div().flex_1().min_w_0().child(Input::new(&board.decision)))
                            .child(solid(btn(
                                format!("run-confirm-{i}"),
                                "确认继续",
                                Some(I::Check),
                                false,
                                cx,
                                move |s, w, cx| {
                                    if let Some(b) = &s.board {
                                        let value = b.decision.read(cx).value().trim().to_owned();
                                        let decision = if value.is_empty() {
                                            "同意".into()
                                        } else {
                                            value
                                        };
                                        s.run_action(
                                            Action::Resolve {
                                                attempt: attempt.clone(),
                                                decision,
                                            },
                                            w,
                                            cx,
                                        )
                                    }
                                },
                            ))),
                    );
            }
        }
        page
    }

    fn step_row(&self, i: usize, step: &Step, closed: bool, cx: &Context<Self>) -> Div {
        let mut bar = row()
            .gap_2()
            .child(label(format!(
                "{:02}   {}    第 {} 次",
                i + 1,
                phase(step.state),
                step.number
            )))
            .child(gap());
        if step.state.retryable() && !closed {
            let attempt = step.attempt.clone();
            bar = bar.child(btn(
                format!("run-retry-{i}"),
                "重试",
                Some(I::Undo),
                false,
                cx,
                move |s, w, cx| {
                    s.run_action(
                        Action::Retry {
                            attempt: attempt.clone(),
                        },
                        w,
                        cx,
                    );
                },
            ));
        }
        if let Some(task) = &step.task {
            let sid = task.session.clone();
            bar = bar.child(btn(
                format!("run-open-{i}"),
                if step.state == Phase::Waiting {
                    "前往审批"
                } else {
                    "查看会话"
                },
                Some(I::ChevronRight),
                false,
                cx,
                move |s, w, cx| {
                    if let Err(e) = s.sync_view(s.selected_id()) {
                        s.notice = e.to_string();
                        return;
                    }
                    if let Some(index) = s.state.threads.iter().position(|t| t.id == sid) {
                        s.open(Some(index), w, cx);
                    } else {
                        s.notice = "找不到对应会话".into();
                    }
                },
            ));
        }
        let mut row = col()
            .gap_1()
            .border_t_1()
            .border_color(rgb(RULE))
            .pt_2()
            .pb_2()
            .child(bar)
            .child(step.spec.prompt.clone());
        if let Some(err) = step
            .error
            .as_ref()
            .or_else(|| step.task.as_ref()?.error.as_ref())
        {
            row = row.child(label(err.clone()).text_color(rgb(0xa33b24)));
        }
        if let Some(task) = &step.task
            && !task.answer.is_empty()
        {
            let end = task.answer.floor_char_boundary(800);
            let more = if end < task.answer.len() { "…" } else { "" };
            row = row.child(label(format!("{}{more}", &task.answer[..end])).mt_1());
        }
        row
    }
}
