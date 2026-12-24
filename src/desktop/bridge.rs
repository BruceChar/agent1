use super::*;
use agent_adapter::Control;

impl Desk {
    pub(super) fn model(&self) -> &Model {
        self.current
            .map(|i| &self.state.threads[i].model)
            .unwrap_or(&self.state.model)
    }
    pub(super) fn running(&self) -> bool {
        self.current.is_some_and(|i| self.state.threads[i].running)
    }
    pub(super) fn sync_view(&mut self, selected: Option<String>) -> Result<()> {
        let revision = self.host.revision();
        let rows = self.host.threads(selected.as_deref())?;
        let report = selected
            .as_deref()
            .map(|sid| self.host.team_for(sid))
            .transpose()?
            .flatten();
        self.collaboration.sync(report);
        self.nav.projects = self.host.projects()?;
        let mut index = std::collections::HashMap::new();
        for (i, t) in self.state.threads.iter().enumerate() {
            index.insert(t.id.clone(), i);
        }
        self.order.clear();
        for t in rows {
            let i = if let Some(&i) = index.get(&t.id) {
                if self.state.threads[i].running && !t.running && t.root == self.state.root {
                    self.explorer.reload(&self.state.root);
                }
                self.state.threads[i] = t;
                i
            } else {
                self.state.threads.push(t);
                self.state.threads.len() - 1
            };
            self.order.push(i);
        }
        self.current = selected.and_then(|id| self.state.threads.iter().position(|t| t.id == id));
        self.revision = revision;
        Ok(())
    }
    pub(super) fn selected_id(&self) -> Option<String> {
        self.current.map(|i| self.state.threads[i].id.clone())
    }
    pub(super) fn start(&mut self, text: String, bot: usize, job: Option<usize>) -> Result<()> {
        let sid = if let Some(id) = self.selected_id().filter(|_| job.is_none()) {
            id
        } else {
            let root = job
                .map(|i| &self.state.jobs[i].root)
                .unwrap_or(&self.state.root);
            let mut model = self.state.model.clone();
            if job.is_some() {
                model.writable = false;
            } else if let Some(choice) = &self.state.chat_choice {
                model.apply_inference(choice.clone())?;
            }
            let project = self.host.add_project(root)?;
            self.host.create_native(&project, &Profile { model, bot })?
        };
        if let Some(i) = job {
            let receipt = self.host.send(sid, text, None)?;
            self.jobs.push((receipt, i));
        } else {
            self.host.submit_composed(
                sid.clone(),
                text,
                self.explorer.refs.clone(),
                self.picked.clone(),
            )?;
            if self.current.is_none() {
                self.remember();
            }
            self.explorer.refs.clear();
            self.picked.clear();
            self.show_archived = false;
            self.sync_view(Some(sid))?;
            self.history.scroll_to_bottom();
        }
        Ok(())
    }
    pub(super) fn stop(&mut self, reason: &str) {
        if self.busy.take().is_some() {
            self.notice = reason.into();
        }
    }
    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.host.revision() == self.revision {
            return;
        }
        // Compare against the previous layout, including the last delta before completion.
        let at_end = self.history.max_offset().height + self.history.offset().y <= px(2.);
        if let Err(e) = self.sync_view(self.selected_id()) {
            self.notice = e.to_string();
            return;
        }
        if at_end {
            self.history.scroll_to_bottom();
        }
        if self.view == Page::Runs
            && let Err(e) = self.refresh_run()
        {
            self.notice = e.to_string();
        }
        let mut remaining = Vec::new();
        for (receipt, i) in std::mem::take(&mut self.jobs) {
            let result = match self.host.task(&receipt.session, &receipt.request_id) {
                Ok(task) if !task.terminal() => {
                    remaining.push((receipt, i));
                    continue;
                }
                Ok(task) => task.error.unwrap_or_else(|| "完成".into()),
                Err(err) => format!("查询结果失败 · {err}"),
            };
            self.state.jobs[i].mark(Local::now().naive_local(), &result);
            self.save();
        }
        self.jobs = remaining;
        cx.notify();
    }
    pub(super) fn events(&self, i: usize, idx: usize, t: &Turn, cx: &Context<Self>) -> Div {
        let mut stack = col().gap_1();
        for (n, e) in t.events.iter().enumerate() {
            let title = e["title"].as_str().unwrap_or_default();
            let detail = e["text"].as_str().unwrap_or_default();
            let status = e["status"].as_str().unwrap_or_default();
            let pending = e["kind"] == "permission" && status == "pending";
            let header = format!("{title} · {status}");
            let mut item = col()
                .p_2()
                .bg(rgb(FAINT))
                .rounded(px(8.))
                .child(label(header));
            if !detail.is_empty() {
                let display = if pending {
                    detail.to_owned()
                } else {
                    detail.chars().take(320).collect()
                };
                item = item.child(div().text_size(px(13.)).child(display));
            }
            if pending {
                item = item.child(self.approval_controls(
                    format!("approval-{idx}-{n}"),
                    &self.state.threads[i].id,
                    &t.id,
                    e,
                    cx,
                ));
            }
            stack = stack.child(item);
        }
        stack
    }

    pub(super) fn approval_controls(
        &self,
        prefix: String,
        sid: &str,
        key: &str,
        e: &serde_json::Value,
        cx: &Context<Self>,
    ) -> Div {
        let mut bar = row().gap_1();
        for (allow, name) in [(false, "拒绝"), (true, "允许本次")] {
            if allow && e["can_allow"] != true {
                continue;
            }
            let request = e["id"].as_str().unwrap_or_default().to_owned();
            let sid = sid.to_owned();
            let key = key.to_owned();
            bar = bar.child(btn(
                format!("{prefix}-{allow}"),
                name,
                None,
                !allow,
                cx,
                move |s, _, _| {
                    if let Err(e) = s.host.control_request(
                        &sid,
                        Some(&key),
                        Control::Decide {
                            request: request.clone(),
                            allow,
                        },
                    ) {
                        s.notice = e.to_string();
                    }
                },
            ));
        }
        bar
    }
}
