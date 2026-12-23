//! Project navigation and window chrome shared by the desktop pages.
use super::*;
use gpui_component::{TitleBar, tooltip::Tooltip};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

const RAIL: f32 = 274.;
const PAPER: u32 = 0xf7f7f7;
type Location = (PathBuf, Option<usize>);

pub(super) struct Navigation {
    pub projects: Vec<PathBuf>,
    collapsed: HashSet<PathBuf>,
    pub searching: bool,
    recent: bool,
    width: Pixels,
    refreshed: Instant,
    pub resizing: bool,
    pub(super) filter: Entity<InputState>,
    _events: Subscription,
    back: Vec<Location>,
    forward: Vec<Location>,
    replay: bool,
}
impl Navigation {
    pub(super) fn refresh_age(&mut self, cx: &mut Context<Desk>) {
        if self.refreshed.elapsed() >= Duration::from_secs(60) {
            self.refreshed = Instant::now();
            cx.notify();
        }
    }
    pub(super) fn new(w: &mut Window, cx: &mut Context<Desk>) -> Self {
        let filter = field("", "搜索项目或会话", 1, w, cx);
        let events = cx.subscribe_in(&filter, w, |s: &mut Desk, _, e: &InputEvent, w, cx| {
            if matches!(e, InputEvent::PressEnter { .. })
                && let Some(&i) = s.groups(cx).iter().flat_map(|(_, v)| v).next()
            {
                s.open(Some(i), w, cx);
            }
            cx.notify()
        });
        Self {
            projects: vec![],
            collapsed: Default::default(),
            searching: false,
            recent: false,
            width: px(RAIL),
            refreshed: Instant::now(),
            resizing: false,
            filter,
            _events: events,
            back: vec![],
            forward: vec![],
            replay: false,
        }
    }
}

pub(super) fn folder_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

pub(super) fn icon_button(
    id: impl Into<String>,
    tip: &'static str,
    icon: I,
    cx: &Context<Desk>,
    action: impl Fn(&mut Desk, &mut Window, &mut Context<Desk>) + 'static,
) -> Stateful<Div> {
    btn(id, "", Some(icon), false, cx, action)
        .size(px(30.))
        .px_0()
        .justify_center()
        .rounded(px(7.))
        .tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
}

fn age(updated: i64, now: i64) -> String {
    if updated <= 0 {
        return String::new();
    }
    let dt = (now - updated).max(0);
    match dt {
        0..60 => "刚刚".into(),
        60..3600 => format!("{} 分钟", dt / 60),
        3600..86400 => format!("{} 小时", dt / 3600),
        86400..604800 => format!("{} 天", dt / 86400),
        _ => chrono::DateTime::from_timestamp(updated, 0)
            .map(|t| t.with_timezone(&Local).format("%m/%d").to_string())
            .unwrap_or_default(),
    }
}

impl Desk {
    pub(super) fn rail(&self, view: Pixels, panel: bool) -> Option<Pixels> {
        let space = view - if panel { px(312.) } else { px(0.) };
        (self.sidebar && space >= px(714.)).then(|| self.nav.width.min(space - px(488.)))
    }

    pub(super) fn resize_handle(&self, width: Pixels, cx: &Context<Self>) -> Stateful<Div> {
        div()
            .id("sidebar-divider")
            .absolute()
            .left(width - px(3.))
            .top(px(46.))
            .bottom_0()
            .w(px(6.))
            .cursor(CursorStyle::ResizeLeftRight)
            .hover(|d| d.bg(rgba(0x88888822)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    s.nav.resizing = true;
                    cx.notify()
                }),
            )
    }

    pub(super) fn resize(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if !self.nav.resizing {
            return;
        }
        if event.pressed_button == Some(MouseButton::Left) {
            self.nav.width = event.position.x.clamp(px(222.), px(410.));
        } else {
            self.nav.resizing = false;
        }
        cx.notify()
    }

    fn toggle_sidebar(&mut self, w: &Window) {
        let panel = self.view == Page::Chat && self.explorer.visible;
        let narrow = w.viewport_size().width < px(1026.) && panel;
        if narrow {
            self.explorer.visible = false;
            self.sidebar = true;
        } else {
            self.sidebar = !self.sidebar;
        }
        self.nav.searching = false;
    }
    fn toggle_search(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self
            .rail(
                w.viewport_size().width,
                self.view == Page::Chat && self.explorer.visible,
            )
            .is_none()
        {
            self.toggle_sidebar(w)
        }
        self.nav.searching = !self.nav.searching;
        if self.nav.searching {
            self.nav.filter.update(cx, |v, cx| {
                v.set_value("", w, cx);
                v.focus(w, cx)
            });
        } else if self.view == Page::Chat {
            self.composer.update(cx, |v, cx| v.focus(w, cx));
        }
    }
    pub(super) fn shortcut(
        &mut self,
        event: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = &event.keystroke;
        let m = key.modifiers;
        if key.key == "escape" && self.nav.searching {
            self.toggle_search(w, cx);
        } else if !m.alt
            && !m.shift
            && if cfg!(target_os = "macos") {
                m.platform
            } else {
                m.control
            }
        {
            match key.key.as_str() {
                "n" => self.open(None, w, cx),
                "k" => self.toggle_search(w, cx),
                "b" => self.toggle_sidebar(w),
                _ => return,
            }
        } else {
            return;
        }
        w.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }
    pub(super) fn remember(&mut self) {
        if self.nav.replay {
            return;
        }
        let here = (self.state.root.clone(), self.current);
        if self.nav.back.last() != Some(&here) {
            self.nav.back.push(here);
        }
        self.nav.forward.clear();
    }
    pub(super) fn travel(&mut self, forward: bool, w: &mut Window, cx: &mut Context<Self>) {
        let here = (self.state.root.clone(), self.current);
        let target = if forward {
            self.nav.forward.pop()
        } else {
            self.nav.back.pop()
        };
        let Some((path, index)) = target else { return };
        self.nav.replay = true;
        if index.is_none() && path != self.state.root {
            self.switch_root(path.clone(), w, cx);
        } else {
            self.open(index, w, cx);
        }
        self.nav.replay = false;
        if (self.state.root.as_path(), self.current) == (path.as_path(), index) {
            if forward {
                self.nav.back.push(here)
            } else {
                self.nav.forward.push(here)
            }
        }
    }

    pub(super) fn title_bar(
        &self,
        sidebar: bool,
        width: Pixels,
        panel: bool,
        cx: &Context<Self>,
    ) -> TitleBar {
        let navigation = row()
            .flex_none()
            .h_full()
            .gap(px(2.))
            .pl(px(if cfg!(target_os = "macos") { 82. } else { 11. }))
            .pr_2()
            .when(sidebar, |d| {
                d.w(width)
                    .bg(rgb(PAPER))
                    .border_r_1()
                    .border_color(rgb(RULE))
            })
            .child(icon_button(
                "sidebar",
                "切换侧栏",
                I::PanelLeft,
                cx,
                |s, w, _| s.toggle_sidebar(w),
            ))
            .child(self.travel_button(false, cx))
            .child(self.travel_button(true, cx));
        let title = if self.view == Page::Chat {
            self.current
                .map(|i| self.state.threads[i].name.clone())
                .unwrap_or_else(|| "新会话".into())
        } else {
            self.view.title().to_owned()
        };
        let mut actions = row()
            .gap(px(3.))
            .flex_none()
            .pr_2()
            .text_size(px(12.))
            .text_color(rgb(0x535353));
        if self.view == Page::Chat {
            actions = actions.child(icon_button(
                "schedule",
                "设为定时任务",
                I::Calendar,
                cx,
                |s, w, cx| s.edit(Page::Jobs, None, w, cx),
            ));
            if let Some(i) = self.current
                && !self.running()
            {
                let archived = self.state.threads[i].archived;
                actions = actions.child(icon_button(
                    "archive",
                    if archived {
                        "恢复会话"
                    } else {
                        "归档会话"
                    },
                    if archived { I::Undo2 } else { I::Inbox },
                    cx,
                    move |s, w, cx| match s.host.archive(&s.state.threads[i].id, !archived) {
                        Ok(()) => s.open(if archived { Some(i) } else { None }, w, cx),
                        Err(e) => s.notice = e.to_string(),
                    },
                ));
            }
            actions = actions
                .child(div().h(px(15.)).w(px(1.)).bg(rgb(RULE)).mx_1())
                .child(icon_button(
                    "project-files",
                    "项目文件",
                    I::FolderOpen,
                    cx,
                    |s, _, _| s.show_files(),
                ))
                .child(
                    icon_button(
                        "show-panel",
                        "切换工作区面板",
                        I::PanelRight,
                        cx,
                        |s, _, _| {
                            s.explorer.visible = !s.explorer.visible;
                            if s.explorer.visible {
                                s.explorer.reload(&s.state.root)
                            }
                        },
                    )
                    .when(panel, |d| d.bg(rgb(SELECT))),
                );
        } else {
            actions = actions.child(btn(
                "home",
                "返回会话",
                Some(I::ArrowLeft),
                false,
                cx,
                |s, _, _| s.go(Page::Chat),
            ));
        }
        TitleBar::new()
            .pl_0()
            .h(px(46.))
            .bg(rgb(WHITE))
            .border_0()
            .child(navigation)
            .child(
                row()
                    .flex_1()
                    .min_w_0()
                    .px(px(18.))
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(title),
                    )
                    .when(self.view == Page::Chat && self.current.is_some(), |d| {
                        d.child(
                            label(folder_name(&self.state.root))
                                .max_w(px(136.))
                                .truncate(),
                        )
                    }),
            )
            .child(actions)
    }
    fn travel_button(&self, forward: bool, cx: &Context<Self>) -> Stateful<Div> {
        let (id, tip, icon, disabled) = if forward {
            (
                "forward",
                "前进",
                I::ArrowRight,
                self.nav.forward.is_empty(),
            )
        } else {
            ("back", "后退", I::ArrowLeft, self.nav.back.is_empty())
        };
        icon_button(id, tip, icon, cx, move |s, w, cx| s.travel(forward, w, cx))
            .when(disabled, |d| d.opacity(0.3).cursor_default())
    }
    pub(super) fn show_files(&mut self) {
        self.explorer.visible = true;
        self.explorer.selected = None;
        self.explorer.tab = Tab::Files;
        self.explorer.reload(&self.state.root);
    }

    pub(super) fn groups(&self, cx: &App) -> Vec<(PathBuf, Vec<usize>)> {
        let query = if self.nav.searching {
            self.nav.filter.read(cx).value().trim().to_lowercase()
        } else {
            String::new()
        };
        if self.nav.recent {
            let items = self
                .order
                .iter()
                .copied()
                .filter(|&i| {
                    let t = &self.state.threads[i];
                    t.archived == self.show_archived
                        && (query.is_empty()
                            || t.name.to_lowercase().contains(&query)
                            || folder_name(&t.root).to_lowercase().contains(&query))
                })
                .collect::<Vec<_>>();
            return if items.is_empty() {
                vec![]
            } else {
                vec![(PathBuf::new(), items)]
            };
        }
        let mut groups: Vec<(PathBuf, Vec<usize>)> = Vec::new();
        let mut index = HashMap::new();
        for root in &self.nav.projects {
            index.insert(root, groups.len());
            groups.push((root.clone(), vec![]));
        }
        for &i in &self.order {
            let t = &self.state.threads[i];
            if t.archived != self.show_archived {
                continue;
            }
            if let Some(&j) = index.get(&t.root) {
                groups[j].1.push(i)
            }
        }
        for (root, items) in &mut groups {
            if !query.is_empty() && !folder_name(root).to_lowercase().contains(&query) {
                items.retain(|&i| self.state.threads[i].name.to_lowercase().contains(&query));
            }
        }
        groups.retain(|(root, items)| {
            !items.is_empty()
                || (!self.show_archived && folder_name(root).to_lowercase().contains(&query))
        });
        groups
    }
    fn open_full(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.opening_full {
            return;
        }
        let Some(full) = self.full.clone() else {
            return;
        };
        self.opening_full = true;
        let project = self.state.root.clone();
        let task = tokio::spawn(async move { full.launch(Some(&project)).await });
        cx.spawn_in(w, async move |weak, cx| {
            let result = task.await;
            let _ = weak.update_in(cx, |desk, _, cx| {
                desk.opening_full = false;
                desk.notice = match result {
                    Ok(Ok(())) => "项目已添加到完整工作台，可在其侧栏打开".into(),
                    Ok(Err(error)) => format!("{error:#}"),
                    Err(error) => error.to_string(),
                };
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn sidebar(&self, width: Pixels, cx: &Context<Self>) -> Div {
        let mut nav = col()
            .gap(px(1.))
            .pt_1()
            .child(btn(
                "new",
                "新会话",
                Some(I::Plus),
                false,
                cx,
                |s, w, cx| s.open(None, w, cx),
            ))
            .child(btn(
                "search",
                "搜索",
                Some(I::Search),
                self.nav.searching,
                cx,
                |s, w, cx| s.toggle_search(w, cx),
            ));
        for (page, icon) in [
            (Page::Jobs, I::Calendar),
            (Page::Skills, I::BookOpen),
            (Page::Bots, I::Bot),
            (Page::Mcp, I::Globe),
        ] {
            nav = nav.child(btn(
                format!("{page:?}"),
                page.title(),
                Some(icon),
                self.view == page,
                cx,
                move |s, _, _| s.go(page),
            ))
        }
        let section = row()
            .pl(px(10.))
            .mt_4()
            .mb_1()
            .child(
                btn(
                    "order",
                    if self.show_archived {
                        "已归档"
                    } else if self.nav.recent {
                        "最近"
                    } else {
                        "项目"
                    },
                    None,
                    false,
                    cx,
                    |s, _, _| s.nav.recent = !s.nav.recent,
                )
                .pl_0()
                .h(px(28.))
                .gap_1()
                .text_size(px(12.))
                .text_color(rgb(MUTED))
                .child(symbol(if self.nav.recent {
                    I::SortDescending
                } else {
                    I::ChevronsUpDown
                }))
                .tooltip(|w, cx| Tooltip::new("按项目分组或按最近使用排列").build(w, cx)),
            )
            .child(gap())
            .child(icon_button(
                "archived",
                if self.show_archived {
                    "返回项目"
                } else {
                    "已归档会话"
                },
                if self.show_archived {
                    I::ArrowLeft
                } else {
                    I::Inbox
                },
                cx,
                |s, _, _| s.show_archived = !s.show_archived,
            ))
            .child(icon_button(
                "open-project",
                "打开项目文件夹",
                I::Plus,
                cx,
                |s, w, cx| s.choose_root(w, cx),
            ));
        let mut list = col()
            .id("recent")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap(px(2.));
        let now = Local::now().timestamp();
        let groups = self.groups(cx);
        if groups.is_empty() {
            list = list.child(
                label(if self.nav.searching {
                    "没有匹配的会话"
                } else {
                    "暂无归档会话"
                })
                .px_3()
                .py_2(),
            )
        }
        for (n, (path, items)) in groups.into_iter().enumerate() {
            if !self.nav.recent {
                let closed = !self.nav.searching && self.nav.collapsed.contains(&path);
                let dir = path.clone();
                let short = folder_name(&path);
                let full = path.display().to_string();
                let group = btn(
                    format!("group-{n}"),
                    short,
                    Some(if closed { I::FolderClosed } else { I::Folder }),
                    false,
                    cx,
                    move |s, w, cx| {
                        if dir != s.state.root {
                            s.switch_root(dir.clone(), w, cx);
                            s.nav.collapsed.remove(&dir);
                        } else if !s.nav.collapsed.remove(&dir) {
                            s.nav.collapsed.insert(dir.clone());
                        }
                    },
                )
                .min_w_0()
                .flex_1()
                .h(px(32.))
                .text_color(rgb(0x4a4a4a))
                .tooltip(move |w, cx| Tooltip::new(full.clone()).build(w, cx));
                list = list.child(
                    row().flex_none().child(group).child(
                        icon_button(
                            format!("new-{n}"),
                            "在此项目中新建会话",
                            I::Plus,
                            cx,
                            move |s, w, cx| {
                                if s.state.root == path {
                                    s.open(None, w, cx)
                                } else {
                                    s.switch_root(path.clone(), w, cx)
                                }
                                s.nav.collapsed.remove(&path);
                            },
                        )
                        .text_color(rgb(MUTED)),
                    ),
                );
                if closed {
                    continue;
                }
            }
            for i in items {
                let t = &self.state.threads[i];
                let stamp = if t.waiting {
                    "待审批".into()
                } else if t.queued > 0 {
                    if t.running {
                        format!("排队 {}", t.queued)
                    } else {
                        format!("暂停 {}", t.queued)
                    }
                } else if t.running {
                    "运行中".into()
                } else {
                    age(t.updated, now)
                };
                let title = format!("{} · {}", folder_name(&t.root), t.name);
                list = list.child(
                    btn(
                        format!("thread-{i}"),
                        t.name.clone(),
                        None,
                        self.view == Page::Chat && self.current == Some(i),
                        cx,
                        move |s, w, cx| s.open(Some(i), w, cx),
                    )
                    .pl(px(if self.nav.recent { 10. } else { 33. }))
                    .h(px(32.))
                    .w_full()
                    .gap_1()
                    .text_size(px(13.))
                    .child(gap())
                    .child(label(stamp).flex_none().text_size(px(11.)))
                    .tooltip(move |w, cx| Tooltip::new(title.clone()).build(w, cx)),
                );
            }
        }
        col()
            .w(width)
            .h_full()
            .flex_none()
            .px(px(10.))
            .bg(rgb(PAPER))
            .border_r_1()
            .border_color(rgb(RULE))
            .child(nav)
            .child(section)
            .when(self.nav.searching, |d| {
                d.child(div().mb_2().child(Input::new(&self.nav.filter)))
            })
            .child(list)
            .when(self.full.is_some(), |d| {
                d.child(
                    btn(
                        "open-full",
                        if self.opening_full {
                            "正在连接…"
                        } else {
                            "完整工作台"
                        },
                        Some(I::PanelRight),
                        false,
                        cx,
                        Self::open_full,
                    )
                    .tooltip(|w, cx| {
                        Tooltip::new("在独立的 Orca 试用窗口中添加当前项目").build(w, cx)
                    }),
                )
            })
            .child(
                btn(
                    "settings",
                    "设置",
                    Some(I::Settings),
                    self.view == Page::Model,
                    cx,
                    |s, w, cx| s.edit(Page::Model, None, w, cx),
                )
                .my_2(),
            )
    }
}
