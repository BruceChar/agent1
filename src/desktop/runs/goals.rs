//! Goal details always use the selected run, even when a different chat is open.
use super::*;
use agent_one::team::{Stage, Team};

const BLUE: u32 = 0x315ea8;
const AMBER: u32 = 0x91471c;

fn panel() -> Div {
    col()
        .w_full()
        .gap_1()
        .p_3()
        .rounded_lg()
        .border_1()
        .border_color(rgb(RULE))
}

fn excerpt(text: &str) -> String {
    let end = text.floor_char_boundary(480);
    if end < text.len() {
        format!("{}…", &text[..end])
    } else {
        text.to_owned()
    }
}

fn priority(state: Phase) -> u8 {
    match state {
        Phase::Waiting | Phase::Review | Phase::Failed | Phase::Interrupted => 0,
        Phase::Running | Phase::Ready | Phase::Paused => 1,
        Phase::Blocked => 2,
        _ => 3,
    }
}

fn audit_record(run: &Run, team: &Team) -> String {
    let mut lines = vec![
        format!("目标   {}", run.steps[0].spec.prompt),
        format!("状态   {}", phase(run.state)),
    ];
    lines.extend(team.notes.iter().map(|n| format!("补充   {}", n.text)));
    if let Some(reason) = &team.rejection {
        lines.push(format!("停止交付   {reason}"));
    }
    for (round, audit) in team.audits.iter().flatten().enumerate() {
        lines.push(format!(
            "\n第 {} 次验收   {}   {}",
            round + 1,
            if audit.goal_passed {
                "通过"
            } else {
                "未通过"
            },
            audit.reason
        ));
        for c in &audit.checks {
            let duty = &team.duties[c.step];
            lines.push(format!(
                "#{}   {}   {}   {}",
                c.step,
                duty.agent,
                if c.passed { "通过" } else { "驳回" },
                run.steps[c.step].spec.prompt
            ));
            if let Some(criteria) = &duty.acceptance {
                lines.push(format!("验收条件   {criteria}"));
            }
            lines.push(format!("依据   {}", c.evidence));
        }
    }
    lines.join("\n")
}

impl Desk {
    pub(super) fn goal_page(
        &self,
        content: Div,
        run: &Run,
        team: &Team,
        back: Stateful<Div>,
        cx: &Context<Self>,
    ) -> Div {
        let leader = team.leader.clone();
        let mut tasks = (0..run.steps.len())
            .filter(|&i| team.current_work(i))
            .collect::<Vec<_>>();
        tasks.sort_by_key(|&i| priority(run.steps[i].state));
        let done = tasks
            .iter()
            .filter(|&&i| run.steps[i].state == Phase::Completed)
            .count();
        let accepted = tasks
            .iter()
            .filter(|&&i| {
                team.last_audit()
                    .is_some_and(|a| a.checks.iter().any(|c| c.step == i && c.passed))
            })
            .count();
        let mut page = content.child(
            row()
                .flex_wrap()
                .gap_1()
                .child(heading("目标看板"))
                .child(gap())
                .child(back)
                .child(solid(btn(
                    "goal-leader",
                    "主会话",
                    Some(I::ArrowRight),
                    false,
                    cx,
                    move |s, w, cx| s.open_member(&leader, w, cx),
                ))),
        );
        let mut summary = col().gap_2().p_4().rounded_lg().bg(rgb(FAINT)).child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .child(run.steps[0].spec.prompt.clone()),
        );
        for note in &team.notes {
            summary = summary.child(label(format!("补充   {}", note.text)));
        }
        let mut stats = row()
            .gap_3()
            .flex_wrap()
            .child(label(phase(run.state)).text_color(rgb(INK)));
        if !tasks.is_empty() {
            stats = stats.child(label(format!("执行完成  {done} / {}", tasks.len())));
            if team.audits.is_some() {
                stats = stats.child(
                    label(format!("验收通过  {accepted} / {}", tasks.len())).text_color(rgb(BLUE)),
                );
            }
            summary = summary.child(
                div()
                    .w_full()
                    .h(px(5.))
                    .rounded_full()
                    .bg(rgb(0xdedee2))
                    .child(
                        div()
                            .h_full()
                            .rounded_full()
                            .bg(rgb(BLUE))
                            .w(relative(done as f32 / tasks.len() as f32)),
                    ),
            );
        }
        if !run.state.finished() {
            let paused = run.paused;
            stats = stats.child(gap()).child(btn(
                "goal-pause",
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
            ));
        }
        page = page.child(summary.child(stats));
        if let Some(audit) = team.last_audit() {
            let title = if audit.goal_passed {
                "独立验收通过"
            } else if let Some(reason) = &team.rejection {
                reason
            } else if run.state.finished() {
                "初验未通过"
            } else {
                "初验未通过，已安排返工"
            };
            page = page.child(
                panel()
                    .debug_selector(|| "goal-verdict".into())
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(if audit.goal_passed { BLUE } else { AMBER }))
                            .child(title.to_owned()),
                    )
                    .child(audit.reason.clone())
                    .child(row().child(gap()).child(btn(
                        "goal-copy-audit",
                        "复制验收记录",
                        None,
                        false,
                        cx,
                        |s, _, cx| {
                            if let Some(r) = s.board.as_ref().and_then(|b| b.report.as_ref())
                                && let Some(team) = &r.team
                            {
                                cx.write_to_clipboard(ClipboardItem::new_string(audit_record(
                                    r, team,
                                )));
                                s.notice = "已复制验收记录".into();
                            }
                        },
                    ))),
            );
        } else if team.audits.is_none() {
            page = page.child(label("历史目标沿用旧流程，无独立验收记录。"));
        }
        if run.state == Phase::Completed {
            if let Some(task) = run.steps.last().and_then(|s| s.task.as_ref()) {
                page = page.child(
                    panel()
                        .child(label("交付报告   ·   完整内容请查看主会话"))
                        .child(excerpt(&task.answer)),
                );
            }
        } else if run.state == Phase::Rejected {
            page = page.child(label(
                "未生成交付报告，已禁止应用改动。请核对下方证据，修订目标后重新发起。",
            ));
        } else if !run.state.finished() {
            page = page.child(label("写入授权、工具审批和停止操作请前往主会话。"));
        }
        for (i, step) in run.steps.iter().enumerate() {
            let duty = &team.duties[i];
            if duty.stage != Stage::Work && step.state != Phase::Completed && !run.state.finished()
            {
                let title = match duty.stage {
                    Stage::Plan => "拆解目标",
                    Stage::Mail => "处理消息",
                    Stage::Review => "复核分工",
                    Stage::Verify => "独立验收",
                    _ => "汇总报告",
                };
                page = page.child(self.goal_controls(panel().child(title), run, i, cx));
            }
        }
        if !tasks.is_empty() {
            page = page.child(label("任务明细   ·   需要处理的任务优先显示").mt_2());
        }
        for i in tasks {
            let step = &run.steps[i];
            let duty = &team.duties[i];
            let mut card = panel()
                .debug_selector(|| format!("goal-work-{i}"))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format!("#{i}   {}", duty.agent)),
                )
                .child(step.spec.prompt.clone());
            if let Some(j) = duty.rework_of {
                card = card.child(label(format!("返工自 #{j}")).text_color(rgb(AMBER)));
                if let Some(t) = &run.steps[j].task
                    && !t.outputs.is_empty()
                {
                    card = card.child(label(format!(
                        "原任务文件变化   {}",
                        excerpt(&t.outputs.join("、"))
                    )));
                }
            }
            if let Some(j) = team.workspace_source(run, i) {
                let access = if j == i {
                    "本轮写入"
                } else {
                    "本轮只读"
                };
                card = card.child(label(format!("沿用 #{j} 的独立工作树   ·   {access}")));
                if duty.rework_of.is_some() && !team.reviewable(run, i) {
                    card = card.child(label("原工作树的改动不进入应用列表").text_color(rgb(AMBER)));
                }
            }
            let parents = step
                .spec
                .after
                .iter()
                .copied()
                .filter(|&j| team.current_work(j))
                .map(|j| {
                    format!(
                        "#{j} {}（{}）",
                        team.duties[j].agent,
                        phase(run.steps[j].state)
                    )
                })
                .collect::<Vec<_>>();
            if !parents.is_empty() {
                card = card.child(label(format!("前置   {}", parents.join("、"))));
            }
            card = card.child(label(format!(
                "验收   {}",
                duty.acceptance.as_deref().unwrap_or("按任务描述核对")
            )));
            if let Some(task) = &step.task {
                if !task.outputs.is_empty() {
                    card = card.child(label(format!(
                        "文件变化   {}",
                        excerpt(&task.outputs.join("、"))
                    )));
                }
                if !task.answer.is_empty() {
                    card = card.child(
                        label(format!("结果   {}", excerpt(&task.answer))).text_color(rgb(INK)),
                    );
                }
            }
            if let Some(check) = team
                .last_audit()
                .and_then(|a| a.checks.iter().find(|c| c.step == i))
            {
                card = card.child(
                    label(format!(
                        "{}   {}",
                        if check.passed { "通过" } else { "驳回" },
                        check.evidence
                    ))
                    .text_color(rgb(if check.passed { BLUE } else { AMBER })),
                );
            }
            page = page.child(self.goal_controls(card, run, i, cx));
        }
        if let Some(audits) = &team.audits {
            for (round, audit) in audits.iter().enumerate() {
                let mut history = panel().child(label(format!(
                    "第 {} 次验收   ·   {}   ·   {}",
                    round + 1,
                    if audit.goal_passed {
                        "通过"
                    } else {
                        "未通过"
                    },
                    audit.reason
                )));
                for check in &audit.checks {
                    history = history.child(label(format!(
                        "#{}   {}   {}   {}",
                        check.step,
                        team.duties[check.step].agent,
                        if check.passed { "通过" } else { "驳回" },
                        check.evidence
                    )));
                }
                if let Some((i, _)) = team
                    .duties
                    .iter()
                    .enumerate()
                    .filter(|(_, d)| d.stage == Stage::Verify)
                    .nth(round)
                {
                    history = self.goal_controls(history, run, i, cx);
                }
                page = page.child(history);
            }
        }
        page
    }

    fn goal_controls(&self, mut card: Div, run: &Run, i: usize, cx: &Context<Self>) -> Div {
        let step = &run.steps[i];
        let mut bar = row()
            .flex_wrap()
            .gap_1()
            .child(
                label(format!("{}   ·   第 {} 次", phase(step.state), step.number)).text_color(
                    rgb(if priority(step.state) == 0 {
                        AMBER
                    } else {
                        MUTED
                    }),
                ),
            )
            .child(gap());
        if let Some(error) = step
            .error
            .as_ref()
            .or_else(|| step.task.as_ref()?.error.as_ref())
        {
            card = card.child(label(error.clone()).text_color(rgb(AMBER)));
        }
        if step.state.retryable() && !run.state.finished() {
            let attempt = step.attempt.clone();
            bar = bar.child(btn(
                format!("goal-retry-{i}"),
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
                    )
                },
            ));
        }
        if let Some(task) = &step.task {
            let sid = task.session.clone();
            bar = bar.child(btn(
                format!("goal-open-{i}"),
                "查看会话",
                Some(I::ChevronRight),
                false,
                cx,
                move |s, w, cx| s.open_member(&sid, w, cx),
            ));
        }
        card.child(bar)
    }
}
