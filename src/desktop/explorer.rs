use super::*;
use agent_one::{git, store::id};
use std::path::Path;

#[derive(Default)]
pub(super) struct Vcs {
    branch: Option<Entity<InputState>>,
    changes: Option<git::Changes>,
    pending: bool,
    notice: String,
    diff: Option<String>,
    request: String,
}

impl Desk {
    fn load_changes(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let root = self.state.root.clone();
        if self.vcs.pending {
            return;
        }
        let request = id();
        self.vcs = Vcs {
            branch: Some(field("", "新分支名", 1, w, cx)),
            request: request.clone(),
            notice: "正在读取变更…".into(),
            ..Default::default()
        };
        let task = tokio::spawn(async move { git::changes(&root).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |s, cx| {
                if s.vcs.request != request {
                    return;
                }
                match result {
                    Ok(Ok(changes)) => {
                        s.vcs.changes = Some(changes);
                        s.vcs.notice.clear();
                    }
                    Ok(Err(e)) => s.vcs.notice = e.to_string(),
                    Err(e) => s.vcs.notice = e.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn open_diff(&mut self, path: String, cx: &mut Context<Self>) {
        let root = self.state.root.clone();
        let request = id();
        self.vcs.request = request.clone();
        self.vcs.diff = Some("加载中…".into());
        let task = tokio::spawn(async move { git::diff(&root, &path).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |s, cx| {
                if s.vcs.request == request {
                    s.vcs.diff = Some(match result {
                        Ok(Ok(diff)) => diff,
                        Ok(Err(e)) => e.to_string(),
                        Err(e) => e.to_string(),
                    });
                    cx.notify();
                }
            });
        })
        .detach();
    }
    fn new_worktree(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.vcs.pending {
            return;
        }
        let Some(field) = &self.vcs.branch else {
            return;
        };
        let branch = field.read(cx).value().trim().to_owned();
        if branch.is_empty() {
            self.vcs.notice = "请先输入分支名".into();
            return;
        }
        let root = self.state.root.clone();
        let target = self.dir.join("worktrees").join(id());
        self.vcs.pending = true;
        self.vcs.notice = "正在从 HEAD 创建工作树…".into();
        let request = self.vcs.request.clone();
        let host = self.host.clone();
        let task = tokio::spawn(async move {
            git::worktree(&root, &target, &branch).await?;
            host.add_project(&target)?;
            Ok::<_, anyhow::Error>(target)
        });
        cx.spawn_in(w, async move |weak, cx| {
            let result = task.await;
            let _ = weak.update_in(cx, |s, w, cx| {
                if request != s.vcs.request {
                    s.notice = match result {
                        Ok(Ok(path)) => format!("已创建工作树 · {}", path.display()),
                        Ok(Err(e)) => e.to_string(),
                        Err(e) => e.to_string(),
                    };
                    cx.notify();
                    return;
                }
                s.vcs.pending = false;
                match result {
                    Ok(Ok(path)) => {
                        s.stash_draft(cx);
                        s.state.root = path;
                        s.state.model.writable = s.state.model.engine == Engine::Acp;
                        s.current = None;
                        s.explorer = Explorer::new(&s.state.root);
                        s.vcs = Default::default();
                        s.restore_draft(w, cx);
                        s.save();
                        s.notice = "已进入独立工作树，原目录中的未提交修改留在原处。".into();
                    }
                    Ok(Err(e)) => s.vcs.notice = e.to_string(),
                    Err(e) => s.vcs.notice = e.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn git_panel(&self, cx: &Context<Self>) -> Div {
        let mut body = col().p_3().gap_2().flex_1().min_h_0();
        if let Some(diff) = &self.vcs.diff {
            return body
                .child(btn(
                    "back-diff",
                    "返回变更",
                    Some(I::ArrowLeft),
                    false,
                    cx,
                    |s, _, _| {
                        s.vcs.diff = None;
                        s.vcs.request = id();
                    },
                ))
                .child(
                    div()
                        .id("diff-text")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .text_size(px(12.))
                        .child(diff.clone()),
                );
        }
        let title = self.vcs.changes.as_ref().map_or("Git", |v| &v.branch);
        body = body.child(
            row()
                .child(div().min_w_0().truncate().child(title.to_owned()))
                .child(gap())
                .child(btn(
                    "reload-changes",
                    "刷新",
                    None,
                    false,
                    cx,
                    |s, w, cx| s.load_changes(w, cx),
                )),
        );
        if !self.vcs.notice.is_empty() {
            body = body.child(label(self.vcs.notice.clone()));
        }
        if let Some(changes) = &self.vcs.changes {
            let mut rows = col()
                .id("changed-files")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll();
            if changes.files.is_empty() {
                rows = rows.child(label("工作区没有变更"));
            }
            for (i, file) in changes.files.iter().enumerate() {
                let path = file.path.clone();
                rows = rows.child(btn(
                    format!("diff-{i}"),
                    format!("{}   {}", file.status, path),
                    None,
                    false,
                    cx,
                    move |s, _, cx| s.open_diff(path.clone(), cx),
                ));
            }
            body = body.child(rows);
            if let Some(branch) = &self.vcs.branch {
                body = body
                    .child(label("从 HEAD 新建分支并切换到独立工作树"))
                    .child(Input::new(branch))
                    .child(btn(
                        "new-worktree",
                        "创建工作树",
                        Some(I::Plus),
                        false,
                        cx,
                        |s, w, cx| s.new_worktree(w, cx),
                    ));
            }
        }
        body
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Tab {
    Files,
    Outputs,
    References,
    Changes,
}
pub(super) struct Explorer {
    pub visible: bool,
    pub refs: Vec<String>,
    pub selected: Option<String>,
    pub tab: Tab,
    dir: String,
    entries: Vec<files::Entry>,
    info: String,
    preview: String,
    can_attach: bool,
    page: usize,
}
fn basename(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_owned()
}
impl Explorer {
    pub fn new(root: &Path) -> Self {
        let mut pane = Self {
            visible: true,
            refs: vec![],
            selected: None,
            tab: Tab::Files,
            dir: String::new(),
            entries: vec![],
            preview: String::new(),
            info: String::new(),
            can_attach: false,
            page: 0,
        };
        pane.reload(root);
        pane
    }
    pub fn reload(&mut self, root: &Path) {
        self.entries.clear();
        self.info.clear();
        match files::list(root, &self.dir) {
            Ok(entries) => self.entries = entries,
            Err(e) => self.info = format!("目录不可用 · {e}"),
        }
        if let Some(name) = self.selected.clone() {
            self.inspect(root, name)
        }
    }
    pub fn clear_context(&mut self) {
        self.dir.clear();
        self.selected = None;
        self.refs.clear();
        self.tab = Tab::Files;
        self.page = 0;
    }
    fn inspect(&mut self, root: &Path, name: String) {
        self.can_attach = false;
        self.preview = match files::preview(root, &name) {
            Ok((mut text, cut)) => {
                self.can_attach = !cut;
                if cut {
                    text.push_str("\n…仅预览前 64 KiB");
                }
                if text.is_empty() {
                    "空文件".into()
                } else {
                    text
                }
            }
            Err(e) => format!("{e}"),
        };
        self.selected = Some(name);
    }
}
impl Desk {
    pub(super) fn choose_root(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            self.notice = "请在当前运行结束后切换目录".into();
            return;
        }
        let selected = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选取工作区目录".into()),
        });
        cx.spawn_in(w, async move |weak, cx| {
            let picked = selected.await;
            let _ = weak.update_in(cx, |s, w, cx| {
                match picked {
                    Ok(Ok(Some(paths))) if !paths.is_empty() && s.busy.is_none() => {
                        let path = paths[0].clone();
                        if path.is_absolute() && path.is_dir() && path != s.state.root {
                            s.stash_draft(cx);
                            let Ok(project) = s.host.add_project(&path) else {
                                s.notice = "无法添加目录".into();
                                return;
                            };
                            s.state.root = s.host.project_path(&project).unwrap_or(path);
                            s.current = None;
                            s.explorer = Explorer::new(&s.state.root);
                            s.go(Page::Chat);
                            s.state.model.writable = s.state.model.engine == Engine::Acp;
                            s.restore_draft(w, cx);
                            s.notice = "已切换工作区，命令行引擎已切换为只读。".into();
                            s.save();
                        }
                    }
                    Ok(Err(e)) => s.notice = e.to_string(),
                    _ => {}
                }
                cx.notify()
            });
        })
        .detach();
    }
    pub(super) fn export_turn(&mut self, i: usize, idx: usize) {
        let t = &mut self.state.threads[i];
        let item = &mut t.turns[idx];
        match files::export(&t.root, &item.answer) {
            Err(e) => self.notice = format!("保存失败 · {e}"),
            Ok(path) => {
                if let Err(e) = self
                    .host
                    .add_outputs(&t.id, &item.id, std::slice::from_ref(&path))
                {
                    self.notice = e.to_string();
                }
                item.outputs.push(path.clone());
                self.explorer.reload(&t.root);
                self.explorer.tab = Tab::Outputs;
                self.explorer.visible = true;
                self.explorer.inspect(&t.root, path);
                self.save();
            }
        }
    }
    pub(super) fn references(&self, cx: &Context<Self>) -> Div {
        let mut items = row().flex_wrap().gap_1().w_full().text_size(px(12.));
        for (i, path) in self.explorer.refs.iter().enumerate() {
            items = items.child(
                btn(
                    format!("detach{i}"),
                    basename(path),
                    Some(I::Close),
                    true,
                    cx,
                    move |s, _, _| {
                        s.explorer.refs.remove(i);
                    },
                )
                .max_w(px(165.)),
            );
        }
        items
    }
    pub(super) fn right_panel(&self, cx: &Context<Self>) -> Div {
        let root = &self.state.root;
        let pane = &self.explorer;
        let mut tabs = row()
            .h(px(53.))
            .gap(px(1.))
            .px_2()
            .flex_none()
            .border_b_1()
            .border_color(rgb(RULE));
        let outputs: Vec<String> = self
            .current
            .map(|i| {
                let mut paths = Vec::new();
                for path in self.state.threads[i]
                    .turns
                    .iter()
                    .rev()
                    .flat_map(|t| &t.outputs)
                {
                    if !paths.contains(path) {
                        paths.push(path.clone())
                    }
                }
                paths
            })
            .unwrap_or_default();
        let refs: Vec<String> = self
            .current
            .map(|i| {
                let mut paths = pane.refs.clone();
                for path in self.state.threads[i]
                    .turns
                    .iter()
                    .rev()
                    .flat_map(|t| &t.references)
                {
                    if !paths.contains(path) {
                        paths.push(path.clone());
                    }
                }
                paths
            })
            .unwrap_or_else(|| pane.refs.clone());
        for (tab, name, count) in [
            (Tab::Files, "文件", 0),
            (Tab::Changes, "变更", 0),
            (Tab::Outputs, "产物", outputs.len()),
            (Tab::References, "引用", refs.len()),
        ] {
            let title = if count == 0 {
                name.to_string()
            } else {
                format!("{name} {count}")
            };
            tabs = tabs.child(
                btn(name, title, None, pane.tab == tab, cx, move |s, w, cx| {
                    if tab == Tab::Changes {
                        s.load_changes(w, cx);
                    }
                    s.explorer.tab = tab;
                    s.explorer.selected = None;
                    s.explorer.page = 0;
                    s.explorer.reload(&s.state.root);
                })
                .px(px(6.)),
            );
        }
        tabs = tabs.child(gap()).child(btn(
            "close-panel",
            "",
            Some(I::Close),
            false,
            cx,
            |s, _, _| s.explorer.visible = false,
        ));
        let side = col()
            .h_full()
            .w(px(302.))
            .flex_none()
            .text_size(px(13.))
            .border_l_1()
            .border_color(rgb(RULE))
            .bg(rgb(0xfcfcfd))
            .child(tabs);
        if pane.tab == Tab::Changes {
            return side.child(self.git_panel(cx));
        }
        let mut body = col().gap_1().p(px(10.)).flex_1().min_h_0();
        if let Some(name) = pane.selected.clone() {
            let show = name.clone();
            let attach = name.clone();
            let picked = pane.refs.contains(&name);
            let mut toolbar = row()
                .child(btn(
                    "back-file",
                    "返回",
                    Some(I::ArrowLeft),
                    false,
                    cx,
                    |s, _, _| s.explorer.selected = None,
                ))
                .child(gap())
                .child(btn(
                    "find-file",
                    "定位",
                    Some(I::Folder),
                    false,
                    cx,
                    move |s, _, cx| {
                        if let Ok(path) = files::resolve(&s.state.root, &show) {
                            cx.reveal_path(&path)
                        } else {
                            s.notice = "文件已失效".into()
                        }
                    },
                ));
            let is_image = files::image_name(&name);
            if picked
                || if is_image {
                    self.model().engine == Engine::Codex
                } else {
                    pane.can_attach
                }
            {
                toolbar = toolbar.child(btn(
                    "quote",
                    if picked { "移除" } else { "引用" },
                    Some(if picked { I::Close } else { I::Plus }),
                    true,
                    cx,
                    move |s, _, _| {
                        let mut refs = s.explorer.refs.clone();
                        switch(&mut refs, &attach);
                        if !picked {
                            if let Err(e) = files::prepare(
                                &s.state.root,
                                &refs,
                                s.model().engine == Engine::Codex,
                            ) {
                                s.notice = format!("{e:#}");
                                return;
                            }
                        }
                        s.explorer.refs = refs;
                    },
                ));
            }
            let image_path = files::resolve(root, &name)
                .ok()
                .filter(|p| is_image && p.metadata().is_ok_and(|m| m.len() <= 12 * 1024 * 1024));
            body = body
                .child(toolbar)
                .child(label(name.clone()).px_2().py_1())
                .child(
                    div()
                        .id(SharedString::from(format!("preview-{name}")))
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .border_t_1()
                        .border_color(rgb(RULE))
                        .p_2()
                        .line_height(px(21.))
                        .whitespace_normal()
                        .map(|d| {
                            if let Some(path) = image_path {
                                d.child(
                                    img(path)
                                        .w_full()
                                        .h(px(270.))
                                        .object_fit(ObjectFit::Contain),
                                )
                            } else {
                                d.child(pane.preview.clone())
                            }
                        }),
                );
            return side.child(body);
        }
        let folder = root
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| root.display().to_string());
        body = body.child(
            row()
                .gap_1()
                .child(
                    btn(
                        "switch-root",
                        folder,
                        Some(I::FolderOpen),
                        false,
                        cx,
                        |s, w, cx| s.choose_root(w, cx),
                    )
                    .min_w_0()
                    .flex_1(),
                )
                .child(
                    btn("reload", "刷新", None, false, cx, |s, _, _| {
                        s.explorer.reload(&s.state.root)
                    })
                    .text_color(rgb(MUTED)),
                ),
        );
        let mut items = Vec::new();
        match pane.tab {
            Tab::Changes => unreachable!(),
            Tab::Files => {
                if !pane.dir.is_empty() {
                    body = body.child(btn(
                        "parent",
                        pane.dir.clone(),
                        Some(I::ArrowLeft),
                        false,
                        cx,
                        |s, _, _| {
                            s.explorer.dir = s
                                .explorer
                                .dir
                                .rsplit_once('/')
                                .map(|p| p.0.to_owned())
                                .unwrap_or_default();
                            s.explorer.page = 0;
                            s.explorer.reload(&s.state.root);
                        },
                    ));
                }
                if !pane.info.is_empty() {
                    body = body.child(label(pane.info.clone()));
                }
                for e in &pane.entries {
                    let detail = if e.directory {
                        String::new()
                    } else if e.bytes < 1024 {
                        format!("{} B", e.bytes)
                    } else {
                        format!("{} K", e.bytes.div_ceil(1024))
                    };
                    items.push((e.path.clone(), e.directory, detail));
                }
            }
            Tab::Outputs => {
                body = body.child(label("本会话保存的回复和运行期间变更的文件").px_2().py_1());
                items.extend(outputs.into_iter().map(|p| (p, false, String::new())));
            }
            Tab::References => {
                body = body.child(
                    label("本次待发送和历史引用，预览当前文件内容")
                        .px_2()
                        .py_1(),
                );
                items.extend(refs.into_iter().map(|p| {
                    let pending = pane.refs.contains(&p);
                    (
                        p,
                        false,
                        if pending {
                            "待发送".into()
                        } else {
                            "历史".into()
                        },
                    )
                }));
            }
        }
        let pages = items.len().div_ceil(80);
        let page = pane.page.min(pages.saturating_sub(1));
        let mut rows = col()
            .id(SharedString::from(format!(
                "dir-{}-{page}-{}",
                pane.dir, pane.tab as u8
            )))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        if items.is_empty() && pane.info.is_empty() {
            rows = rows.child(
                label(match pane.tab {
                    Tab::Changes => unreachable!(),
                    Tab::Files => "当前目录为空。选择已有项目，或保存一条回复。",
                    Tab::Outputs => "点击回复下的「保存为文件」，可生成 Markdown。",
                    Tab::References => "在「文件」中打开文本，点击「引用」即可加入输入框。",
                })
                .p_2(),
            );
        }
        for (idx, (name, dir, detail)) in items.into_iter().skip(page * 80).take(80).enumerate() {
            let caption = if pane.tab == Tab::Files {
                basename(&name)
            } else {
                name.clone()
            };
            rows = rows.child(
                btn(
                    format!("entry{idx}"),
                    caption,
                    Some(if dir { I::Folder } else { I::File }),
                    false,
                    cx,
                    move |s, _, _| {
                        if dir {
                            s.explorer.dir = name.clone();
                            s.explorer.page = 0;
                            s.explorer.reload(&s.state.root);
                        } else {
                            s.explorer.inspect(&s.state.root, name.clone());
                        }
                    },
                )
                .child(gap())
                .child(label(detail).flex_none().text_size(px(11.)))
                .w_full(),
            );
        }
        body = body.child(rows);
        if pages > 1 {
            body = body.child(
                row()
                    .child(btn(
                        "prev",
                        "",
                        Some(I::ArrowLeft),
                        false,
                        cx,
                        move |s, _, _| s.explorer.page = page.saturating_sub(1),
                    ))
                    .child(label(format!("{} / {pages}", page + 1)))
                    .child(btn(
                        "next",
                        "",
                        Some(I::ArrowRight),
                        false,
                        cx,
                        move |s, _, _| s.explorer.page = (page + 1).min(pages - 1),
                    )),
            );
        }
        side.child(
            body.child(
                btn(
                    "choose-folder",
                    "打开文件夹",
                    Some(I::FolderOpen),
                    false,
                    cx,
                    |s, w, cx| s.choose_root(w, cx),
                )
                .border_t_1()
                .border_color(rgb(RULE))
                .text_color(rgb(MUTED)),
            ),
        )
    }
}
