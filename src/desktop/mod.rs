use agent_one::{agent, domain::*, files, mcp, wire, workbench::Workbench};
mod answers;
mod bridge;
mod catalog;
mod commands;
mod conversation;
mod dialogs;
mod explorer;
mod forms;
mod inference;
#[cfg(not(test))]
mod ipc;
mod remote;
#[cfg(test)]
use Workbench as DesktopHost;
#[cfg(not(test))]
pub(crate) use ipc::{attach, serve, wake};
#[cfg(not(test))]
use remote::Remote as DesktopHost;
mod manager;
mod pty;
mod queue;
mod review;
mod runs;
mod shell;
mod teams;
mod terminal;
mod timeline;
use conversation::Draft;
use forms::Form;
use shell::icon_button;
#[cfg(test)]
mod tests;
use anyhow::{Context as _, Result, ensure};
use chrono::{Local, NaiveTime};
use explorer::{Explorer, Tab};
use gpui::{Context, prelude::*, *};
use gpui_component::{
    Icon, IconName as I, Root, Theme, ThemeMode,
    input::{Input, InputEvent, InputState},
};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

const INK: u32 = 0x202020;
const MUTED: u32 = 0x737373;
const RULE: u32 = 0xe6e6e6;
const FAINT: u32 = 0xf4f4f4;
const SELECT: u32 = 0xe9e9e9;
const WHITE: u32 = 0xffffff;
const PANEL_WIDTH: f32 = 312.;
const FONT: &str = if cfg!(target_os = "macos") {
    "PingFang SC"
} else {
    "Microsoft YaHei UI"
};
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    Chat,
    Runs,
    Bots,
    Skills,
    Mcp,
    Jobs,
    Model,
    Tool,
}
impl Page {
    fn title(self) -> &'static str {
        match self {
            Self::Bots => "Bot 管理",
            Self::Skills => "技能管理",
            Self::Mcp => "MCP 连接",
            Self::Jobs => "定时任务",
            Self::Model => "引擎设置",
            Self::Chat => "新会话",
            Self::Runs => "并行任务",
            Self::Tool => "调用工具",
        }
    }
}
enum Message {
    Discovery(Result<Vec<String>>),
    Tool(Result<String>),
}
struct Active {
    receiver: mpsc::Receiver<Message>,
    cancel: Arc<AtomicBool>,
    server: Option<Server>,
    start: Instant,
}
impl Drop for Active {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}
struct Desk {
    terminal: Option<terminal::Panel>,
    collaboration: teams::Inline,
    board: Option<runs::Board>,
    drafts: std::collections::HashMap<(PathBuf, Option<usize>), Draft>,
    picked: Vec<PathBuf>,
    explorer: Explorer,
    host: Arc<DesktopHost>,
    state: Workspace,
    dir: PathBuf,
    revision: u64,
    order: Vec<usize>,
    show_archived: bool,
    nav: shell::Navigation,
    vcs: explorer::Vcs,
    view: Page,
    bot: usize,
    current: Option<usize>,
    form: Option<Form>,
    composer: Entity<InputState>,
    _input_subscriptions: [Subscription; 2],
    history: ScrollHandle,
    answers: answers::Cache,
    sidebar: bool,
    pending_choice: Option<Inference>,
    section: inference::Field,
    completion: commands::Completion,
    catalog: catalog::Catalog,
    manual_model: Entity<InputState>,
    preload_models: bool,
    notice: String,
    busy: Option<Active>,
    tick: Instant,
    tool_output: String,
}

fn row() -> Div {
    div().flex().flex_row().items_center()
}
fn col() -> Div {
    div().flex().flex_col()
}
fn label(s: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(12.))
        .text_color(rgb(MUTED))
        .line_height(px(19.))
        .child(s.into())
}
fn heading(s: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(19.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(s.into())
}
fn symbol(i: I) -> Icon {
    Icon::new(i).size(px(16.))
}
fn gap() -> Div {
    div().flex_1()
}
fn btn(
    id: impl Into<String>,
    caption: impl Into<String>,
    icon: Option<I>,
    selected: bool,
    cx: &Context<Desk>,
    action: impl Fn(&mut Desk, &mut Window, &mut Context<Desk>) + 'static,
) -> Stateful<Div> {
    let text = caption.into();
    let id = id.into();
    let hover = if matches!(
        id.as_str(),
        "send" | "stop" | "submit" | "add" | "review-apply"
    ) {
        0x404047
    } else {
        SELECT
    };
    row()
        .debug_selector(|| id.clone())
        .id(SharedString::from(id))
        .cursor_pointer()
        .flex_none()
        .rounded(px(7.))
        .h(px(34.))
        .px(px(10.))
        .gap(px(8.))
        .when(selected, |d| {
            d.bg(rgb(SELECT)).font_weight(FontWeight::MEDIUM)
        })
        .hover(move |d| d.bg(rgb(hover)))
        .when_some(icon, |d, i| d.child(symbol(i)))
        .when(!text.is_empty(), |d| {
            d.child(div().min_w_0().truncate().child(text))
        })
        .on_click(cx.listener(move |this, _, win, cx| {
            this.notice.clear();
            action(this, win, cx);
            cx.notify()
        }))
}
fn solid(d: Stateful<Div>) -> Stateful<Div> {
    d.bg(rgb(INK)).text_color(rgb(WHITE))
}
fn switch(list: &mut Vec<String>, s: &str) {
    if list.iter().any(|k| k == s) {
        list.retain(|k| k != s)
    } else {
        list.push(s.to_string())
    }
}
fn field(
    value: &str,
    ph: &str,
    rows: usize,
    w: &mut Window,
    cx: &mut Context<Desk>,
) -> Entity<InputState> {
    cx.new(|cx| {
        let s = InputState::new(w, cx).placeholder(ph.to_owned());
        let s = if rows > 1 { s.auto_grow(rows, 7) } else { s };
        s.default_value(value.to_owned())
    })
}
impl Desk {
    fn new(
        host: Arc<DesktopHost>,
        dir: PathBuf,
        state: Workspace,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let composer = field("", "和 Codex 一起工作…", 2, w, cx);
        let sub = cx.subscribe_in(&composer, w, |this: &mut Self, _, e: &InputEvent, w, cx| {
            if matches!(e, InputEvent::Change) {
                this.completion = Default::default();
                cx.notify();
            }
            if matches!(e, InputEvent::PressEnter { secondary: true }) && this.view == Page::Chat {
                this.send(w, cx)
            }
        });
        cx.spawn(async move |weak, cx| {
            loop {
                let Ok(working) = weak.update(cx, |d, cx| {
                    d.poll(cx);
                    d.busy.is_some() || d.state.threads.iter().any(|t| t.running)
                }) else {
                    break;
                };
                Timer::after(Duration::from_millis(if working { 36 } else { 350 })).await;
            }
        })
        .detach();
        composer.update(cx, |s, cx| s.focus(w, cx));
        Self {
            terminal: None,
            collaboration: Default::default(),
            board: None,
            drafts: Default::default(),
            picked: vec![],
            explorer: Explorer::new(&state.root),
            host,
            order: vec![],
            revision: 0,
            show_archived: false,
            nav: shell::Navigation::new(w, cx),
            vcs: Default::default(),
            state,

            dir,
            view: Page::Chat,
            bot: 0,
            current: None,
            form: None,
            composer,
            _input_subscriptions: [sub, Self::completion_keys(w, cx)],
            history: ScrollHandle::new(),
            answers: Default::default(),
            sidebar: true,
            pending_choice: None,
            section: Default::default(),
            completion: Default::default(),
            catalog: Default::default(),
            manual_model: field("", "自定义模型 ID", 1, w, cx),
            preload_models: false,
            notice: String::new(),
            busy: None,
            tick: Instant::now(),
            tool_output: String::new(),
        }
    }
    fn save(&mut self) {
        if let Err(e) = self.host.save_settings(&self.state) {
            self.notice = format!("保存失败 · {e}")
        }
    }
    fn go(&mut self, p: Page) {
        self.pending_choice = None;
        self.catalog.discard();
        self.completion = Default::default();
        self.nav.searching = false;
        self.view = p;
        self.form = None;
        self.tool_output.clear()
    }
    fn open(&mut self, index: Option<usize>, w: &mut Window, cx: &mut Context<Self>) {
        if self.current != index {
            self.remember();
        }
        self.stash_draft(cx);
        if index.is_none() {
            self.bot = 0;
            self.show_archived = false;
        }
        self.go(Page::Chat);
        let selected = index.map(|i| self.state.threads[i].id.clone());
        if let Err(e) = self.sync_view(selected) {
            self.notice = e.to_string();
            return;
        }
        self.explorer.clear_context();
        self.vcs = Default::default();
        if let Some(i) = index {
            self.bot = self.state.threads[i].bot;
            self.show_archived = self.state.threads[i].archived;
            if self.state.root != self.state.threads[i].root {
                self.state.model.writable = self.state.model.engine == Engine::Acp;
            }
            self.state.root = self.state.threads[i].root.clone();
        }
        self.explorer.reload(&self.state.root);
        self.restore_draft(w, cx);
        self.history.scroll_to_bottom()
    }
    fn poll(&mut self, cx: &mut Context<Self>) {
        #[cfg(not(test))]
        match self.host.0.check() {
            Ok(true) => {
                cx.activate(true);
                if let Err(e) = ipc::acknowledge(&self.dir) {
                    self.notice = format!("确认窗口已打开时出错 · {e}");
                    cx.notify();
                }
            }
            Ok(false) => (),
            Err(e) => {
                self.notice = e.to_string();
                cx.notify();
                return;
            }
        }
        self.nav.refresh_age(cx);
        self.poll_terminal(cx);
        self.refresh(cx);
        if self.preload_models {
            self.load_catalog(false, cx);
        }
        if let Some(a) = self.busy.as_ref() {
            if a.start.elapsed() >= Duration::from_secs(120) {
                self.stop("等待服务超时");
                cx.notify();
                return;
            }
            let server = a.server.clone();
            if let Ok(message) = a.receiver.try_recv() {
                match message {
                    Message::Discovery(r) => {
                        self.busy = None;
                        match r {
                            Ok(tools) => {
                                let mut sv = server.clone().unwrap();
                                sv.tools = tools;
                                self.state.servers.push(sv);
                                self.go(Page::Mcp);
                                self.notice = "已连接。启用后可在 Bot 管理中授权。".into();
                                self.save()
                            }
                            Err(e) => self.notice = format!("连接失败 · {e}"),
                        }
                    }
                    Message::Tool(r) => {
                        self.busy = None;
                        self.notice = "工具结果仅在此显示，未转交给模型。".into();
                        self.tool_output = r
                            .unwrap_or_else(|e| format!("调用失败 · {e}"))
                            .chars()
                            .take(8000)
                            .collect();
                    }
                }
            }
            cx.notify()
        } else if self.tick.elapsed() >= Duration::from_secs(5) {
            self.tick = Instant::now();
            let n = Local::now().naive_local();
            if let Some(i) = self
                .state
                .jobs
                .iter()
                .position(|j| j.due(n) && j.receipt.is_none())
            {
                let j = &mut self.state.jobs[i];
                j.mark(n, "执行中");
                let q = j.prompt.clone();
                let b = j.bot;
                if let Err(e) = self
                    .host
                    .save_settings(&self.state)
                    .and_then(|_| self.start(q, b, Some(i)))
                {
                    self.state.jobs[i].mark(n, &format!("启动失败 · {e}"));
                    self.save();
                }
                cx.notify()
            }
        }
    }
}
impl Render for Desk {
    fn render(&mut self, win: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = self.explorer.visible && self.view == Page::Chat;
        let width = win.viewport_size().width;
        let rail = self.rail(width, panel);
        let top = self.title_bar(rail.is_some(), rail.unwrap_or_default(), panel, cx);
        let mut main = col().h_full().min_w_0().flex_1().bg(rgb(WHITE));
        if !self.notice.is_empty() {
            main = main.child(
                row()
                    .w_full()
                    .py_1()
                    .px_4()
                    .gap_2()
                    .bg(rgb(FAINT))
                    .child(label(self.notice.clone()).flex_1())
                    .child(btn("dismiss", "", Some(I::Close), false, cx, |_, _, _| {})),
            )
        }
        if self.view == Page::Chat {
            let chat_width = width
                - px(shell::STRIP)
                - rail.unwrap_or_default()
                - if panel { px(PANEL_WIDTH) } else { px(0.) };
            main = main.child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(self.chat(chat_width, win, cx)),
            )
        } else {
            main = main.child(
                div()
                    .id(SharedString::from(format!(
                        "page-{:?}-{}-{}",
                        self.view,
                        self.form.is_some(),
                        self.board
                            .as_ref()
                            .filter(|_| self.view == Page::Runs)
                            .map_or("", runs::Board::selected)
                    )))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(self.manager(cx)),
            )
        }
        col()
            .size_full()
            .font_family(FONT)
            .text_size(px(14.))
            .text_color(rgb(INK))
            .bg(rgb(WHITE))
            .relative()
            .capture_key_down(cx.listener(|s, e, w, cx| s.shortcut(e, w, cx)))
            .on_mouse_move(cx.listener(|s, e, _, cx| s.resize(e, cx)))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, _, _, _| s.nav.resizing = false),
            )
            .child(top)
            .child(
                row()
                    .w_full()
                    .min_h_0()
                    .flex_1()
                    .child(self.management_strip(cx))
                    .when_some(rail, |d, width| d.child(self.sidebar(width, cx)))
                    .child(main)
                    .when(panel, |d| d.child(self.right_panel(cx))),
            )
            .when_some(rail, |d, width| d.child(self.resize_handle(width, cx)))
    }
}
pub(super) fn window(
    host: Arc<DesktopHost>,
    dir: PathBuf,
    project: String,
    smoke: bool,
    resume: Option<String>,
    terminal: bool,
) -> Result<()> {
    let mut state = host.settings()?;
    let path = host.project_path(&project)?;
    if path != state.root {
        state.model.writable = state.model.engine == Engine::Acp;
    }
    state.root = path;
    if smoke {
        state.jobs.clear();
    }

    Application::new()
        .with_assets(gpui_component_assets::Assets)
        .run(move |cx: &mut App| {
            gpui_component::init(cx);
            Theme::change(ThemeMode::Light, None, cx);
            cx.on_window_closed(|cx| {
                if cx.windows().is_empty() {
                    cx.quit()
                }
            })
            .detach();
            let mut initial = size(px(1280.), px(800.));
            if let Some(display) = cx.primary_display() {
                let screen = display.bounds().size;
                initial.width = (screen.width - px(48.)).clamp(px(780.), initial.width);
                initial.height = (screen.height - px(112.)).clamp(px(560.), initial.height);
            }
            let bounds = Bounds::centered(None, initial, cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(780.), px(560.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Agent One".into()),
                        ..gpui_component::TitleBar::title_bar_options()
                    }),
                    ..Default::default()
                },
                move |win, cx| {
                    cx.activate(true);
                    let desk = cx.new(|cx| {
                        let mut desk = Desk::new(host, dir, state, win, cx);
                        if let Err(e) = desk.sync_view(resume) {
                            desk.notice = format!("同步会话失败 · {e:#}");
                        }
                        desk.refresh_jobs();
                        if let Some(i) = desk.current {
                            desk.open(Some(i), win, cx);
                            if terminal {
                                desk.connect_terminal("pty.read", win, cx);
                            }
                        }
                        desk.preload_models = !smoke;
                        desk
                    });
                    if smoke {
                        let desk = desk.clone();
                        cx.spawn(async move |cx| {
                            Timer::after(Duration::from_millis(950)).await;
                            let _ = desk.update(cx, |d, cx| {
                                assert!(d.revision > 0);
                                cx.quit();
                            });
                        })
                        .detach();
                    }
                    cx.new(|cx| Root::new(desk, win, cx))
                },
            )
            .expect("打开 GPUI 窗口");
        });
    Ok(())
}
