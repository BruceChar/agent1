use agent_one::{agent, domain::*, files, mcp, wire, workbench::Workbench};
mod bridge;
mod explorer;
mod inference;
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

const INK: u32 = 0x222328;
const MUTED: u32 = 0x65676f;
const RULE: u32 = 0xe6e6ea;
const FAINT: u32 = 0xf6f6f8;
const SELECT: u32 = 0xe9e9ee;
const WHITE: u32 = 0xffffff;
const FONT: &str = if cfg!(target_os = "macos") {
    "PingFang SC"
} else {
    "Microsoft YaHei UI"
};
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    Chat,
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
            Self::Tool => "调用工具",
        }
    }
}
struct Form {
    engine: Engine,
    writable: bool,
    fields: Vec<(&'static str, Entity<InputState>)>,
    editing: Option<usize>,
    bot: usize,
    period: usize,
    skills: Vec<String>,
    servers: Vec<String>,
}
impl Form {
    fn val(&self, i: usize, cx: &App) -> String {
        self.fields[i].1.read(cx).value().trim().to_string()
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
    drafts: std::collections::HashMap<(PathBuf, Option<usize>), (String, Vec<String>)>,
    explorer: Explorer,
    host: Arc<Workbench>,
    state: Workspace,
    dir: PathBuf,
    jobs: Vec<(String, usize)>,
    revision: u64,
    order: Vec<usize>,
    show_archived: bool,
    projects: Option<Vec<PathBuf>>,
    vcs: explorer::Vcs,
    view: Page,
    bot: usize,
    current: Option<usize>,
    form: Option<Form>,
    composer: Entity<InputState>,
    _subscription: Subscription,
    history: ScrollHandle,
    sidebar: bool,
    pick: bool,
    picker: Option<inference::Picker>,
    catalog: inference::Catalog,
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
    let hover = if matches!(id.as_str(), "send" | "stop" | "submit" | "add") {
        0x404047
    } else {
        SELECT
    };
    row()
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
fn key_ok(name: &str) -> bool {
    name.len() <= 80
        && name
            .bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
}
impl Desk {
    fn new(
        host: Arc<Workbench>,
        dir: PathBuf,
        state: Workspace,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let composer = field("", "输入需求，或从右侧引用文件…", 2, w, cx);
        let sub = cx.subscribe_in(&composer, w, |this: &mut Self, _, e: &InputEvent, w, cx| {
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
            drafts: Default::default(),
            explorer: Explorer::new(&state.root),
            host,
            jobs: vec![],
            order: vec![],
            revision: 0,
            show_archived: false,
            projects: None,
            vcs: Default::default(),
            state,

            dir,
            view: Page::Chat,
            bot: 0,
            current: None,
            form: None,
            composer,
            _subscription: sub,
            history: ScrollHandle::new(),
            sidebar: true,
            pick: false,
            picker: None,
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
        self.picker = None;
        self.projects = None;
        self.view = p;
        self.form = None;
        self.pick = false;
        self.tool_output.clear()
    }
    fn clear(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.composer.update(cx, |s, cx| {
            s.set_value("", w, cx);
            s.focus(w, cx)
        });
    }
    fn stash_draft(&mut self, cx: &App) {
        let text = self.composer.read(cx).value().to_string();
        let refs = std::mem::take(&mut self.explorer.refs);
        if !text.is_empty() || !refs.is_empty() {
            self.drafts
                .insert((self.state.root.clone(), self.current), (text, refs));
        }
    }
    fn restore_draft(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let (text, refs) = self
            .drafts
            .remove(&(self.state.root.clone(), self.current))
            .unwrap_or_default();
        self.explorer.refs = refs;
        self.composer.update(cx, |s, cx| {
            s.set_value(text, w, cx);
            s.focus(w, cx);
        });
    }
    fn open(&mut self, index: Option<usize>, w: &mut Window, cx: &mut Context<Self>) {
        self.stash_draft(cx);
        if index.is_none() {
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
            if self.state.root != self.state.threads[i].root {
                self.state.model.writable = self.state.model.engine == Engine::Acp;
            }
            self.state.root = self.state.threads[i].root.clone();
        }
        self.explorer.reload(&self.state.root);
        self.restore_draft(w, cx);
        self.history.scroll_to_bottom()
    }
    fn edit(&mut self, p: Page, index: Option<usize>, w: &mut Window, cx: &mut Context<Self>) {
        self.go(p);
        let mut f = Form {
            engine: self.state.model.engine,
            writable: self.state.model.writable,
            fields: vec![],
            editing: index,
            bot: self.bot,
            period: 0,
            skills: vec![],
            servers: vec![],
        };
        let draft = self.composer.read(cx).value().to_string();
        let mut add =
            |name, value: &str, ph: &str, n| f.fields.push((name, field(value, ph, n, w, cx)));
        match p {
            Page::Model => {
                let m = &self.state.model;
                add(
                    "Chat Completions 地址",
                    &m.endpoint,
                    "http://127.0.0.1:11434/v1/chat/completions",
                    1,
                );
                add("模型名称", &m.model, "服务端提供的模型 ID", 1);
                add(
                    "密钥环境变量名 · 可留空",
                    &m.key_env,
                    "例如 ADE_API_KEY，请勿输入密钥",
                    1,
                );
                add(
                    "程序路径 · 留空自动查找",
                    &m.bin,
                    "填写可执行文件的绝对路径",
                    1,
                );
            }
            Page::Bots => {
                let b = index
                    .map(|i| self.state.bots[i].clone())
                    .unwrap_or_default();
                add("名称", &b.name, "例如 会议助手", 1);
                add(
                    "职责与工作方式",
                    &b.instructions,
                    "描述需要完成的工作和输出格式",
                    3,
                );
                f.skills = b.skills;
                f.servers = b.servers;
            }
            Page::Skills => add(
                "本地技能目录或 SKILL.md 路径",
                "",
                "粘贴已下载的技能路径",
                1,
            ),
            Page::Mcp => {
                add("连接名", "", "如 团队知识库", 1);
                add(
                    "地址或本地程序的 JSON 参数数组",
                    "",
                    "https://…/mcp 或 sse+https://…/sse",
                    2,
                );
                add("授权环境变量名 · 可留空", "", "例如 ADE_DOCS_TOKEN", 1)
            }
            Page::Tool => {
                add("已授权的连接名", "", "点击下方工具可自动填写", 1);
                add("工具名称", "", "选择工具或输入名称", 1);
                add("JSON 参数", "{}", "{}", 3)
            }
            Page::Jobs => {
                let j = index.map(|i| &self.state.jobs[i]);
                let question = if let Some(j) = j {
                    j.prompt.clone()
                } else {
                    if draft.trim().is_empty() {
                        self.current
                            .and_then(|i| self.state.threads[i].turns.last())
                            .map(|t| t.question.clone())
                            .unwrap_or_default()
                    } else {
                        draft
                    }
                };
                if let Some(j) = j {
                    f.bot = j.bot;
                    f.period = j.period
                }
                add("任务名称", j.map_or("", |j| &j.name), "如 每周回顾", 1);
                add("执行指令", &question, "每次在独立会话运行", 3);
                add("本地时间", j.map_or("09:00", |j| &j.time), "HH:MM", 1);
            }
            Page::Chat => {}
        }
        if let Some((_, v)) = f.fields.first() {
            v.update(cx, |s, cx| s.focus(w, cx))
        }
        self.form = Some(f)
    }
    fn commit(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let f = self.form.as_ref().context("无编辑内容")?;
        let name = f.val(0, cx);
        ensure!(self.busy.is_none(), "请先完成或停止当前任务");
        ensure!(!name.is_empty() || self.view == Page::Model, "请填写第一项");
        let s = &mut self.state;
        match self.view {
            Page::Model => {
                let model = f.val(1, cx);
                if f.engine != Engine::Http {
                    let bin = f.val(3, cx).trim_matches('"').to_string();
                    if !bin.is_empty() {
                        if f.engine == Engine::Dsh {
                            agent_one::dsh::program(&bin)?;
                        } else {
                            agent::executable(&bin, "codex")?;
                        }
                    }
                    s.set_model(Model {
                        engine: f.engine,
                        bin,
                        model,
                        writable: f.writable || f.engine == Engine::Acp,
                        ..Default::default()
                    });
                } else {
                    let key_env = f.val(2, cx);
                    if !name.is_empty() {
                        wire::endpoint(&name)?;
                        ensure!(!model.is_empty(), "请填写模型名称")
                    }
                    ensure!(
                        key_ok(&key_env),
                        "仅填写环境变量名，使用大写字母、数字和下划线"
                    );
                    s.set_model(Model {
                        endpoint: name,
                        model,
                        key_env,
                        engine: Engine::Http,
                        ..Default::default()
                    });
                }
            }
            Page::Bots => {
                ensure!(
                    !s.bots
                        .iter()
                        .enumerate()
                        .any(|(i, b)| b.name == name && f.editing != Some(i)),
                    "Bot 名称重复"
                );
                let bot = Bot {
                    name,
                    instructions: f.val(1, cx),
                    skills: f.skills.clone(),
                    servers: f.servers.clone(),
                };
                if let Some(i) = f.editing {
                    s.bots[i] = bot;
                    for j in &mut s.jobs {
                        if j.bot == i {
                            j.set_active(false)
                        }
                    }
                } else {
                    s.bots.push(bot)
                }
            }
            Page::Skills => {
                let skill = import_skill(std::path::Path::new(name.trim_matches('"')))?;
                ensure!(
                    !s.skills.iter().any(|b| b.name == skill.name),
                    "该技能已存在"
                );
                s.skills.push(skill);
                self.notice = "已导入说明。请审阅正文，再启用并分配给 Bot。".into()
            }
            Page::Jobs => {
                let time = f.val(2, cx);
                let prompt = f.val(1, cx);
                ensure!(!prompt.is_empty(), "请输入执行指令");
                NaiveTime::parse_from_str(&time, "%H:%M")
                    .context("请填写 24 小时制时间，如 09:30")?;
                let job = Job {
                    root: f
                        .editing
                        .map(|i| s.jobs[i].root.clone())
                        .unwrap_or_else(|| s.root.clone()),
                    name,
                    bot: f.bot,
                    prompt,
                    time,
                    period: f.period,
                    active: false,
                    since: 0,
                    status: "已暂停".into(),
                };
                if let Some(i) = f.editing {
                    ensure!(
                        !self.jobs.iter().any(|(_, k)| *k == i),
                        "请等待该任务运行结束后再编辑"
                    );
                    s.jobs[i] = job
                } else {
                    s.jobs.push(job)
                }
                self.notice = "任务已保存。确认执行 Bot 和时间后开启。".into()
            }
            Page::Mcp | Page::Tool => {
                let discover = self.view == Page::Mcp;
                let server = if discover {
                    ensure!(!s.servers.iter().any(|v| v.name == name), "连接名重复");
                    let env = f.val(2, cx);
                    ensure!(key_ok(&env), "请输入环境变量名");
                    let address = f.val(1, cx);
                    ensure!(!address.is_empty(), "请填写地址或本地程序");
                    Server {
                        name,
                        address,
                        env,
                        enabled: false,
                        tools: vec![],
                    }
                } else {
                    let allowed = &s.bots[self.bot].servers;
                    s.servers
                        .iter()
                        .find(|v| v.name == name && v.enabled && allowed.contains(&v.name))
                        .context("请先在 Bot 管理授权此连接")?
                        .clone()
                };
                let tool = f.val(1, cx);
                let args = if discover {
                    None
                } else {
                    ensure!(server.tools.contains(&tool), "未发现该工具");
                    Some(serde_json::from_str(&f.val(2, cx)).context("JSON 参数无效")?)
                };
                let (tx, rx) = mpsc::channel();
                let cancel: Arc<AtomicBool> = Arc::default();
                self.busy = Some(Active {
                    receiver: rx,
                    cancel: cancel.clone(),
                    server: Some(server.clone()),
                    start: Instant::now(),
                });
                std::thread::spawn(move || {
                    let msg = if let Some(a) = args {
                        Message::Tool(
                            mcp::run(&server, Some((&tool, a)), cancel)
                                .and_then(|x| Ok(serde_json::to_string_pretty(&x)?)),
                        )
                    } else {
                        Message::Discovery(
                            mcp::run(&server, None, cancel)
                                .and_then(|v| Ok(serde_json::from_value(v)?)),
                        )
                    };
                    let _ = tx.send(msg);
                });
                self.notice = "正在请求 MCP 服务…".into();
                return Ok(());
            }
            _ => {}
        }
        self.form = None;
        self.host.save_settings(&self.state)?;
        Ok(())
    }
    fn send(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.picker = None;
        if self.current.is_some_and(|i| self.state.threads[i].archived) {
            return;
        }
        if self.busy.is_some() || self.running() {
            self.notice = "请等待当前任务完成".into();
            cx.notify();
            return;
        }
        self.pick = false;
        let text = self.composer.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return;
        }
        if !self.model().configured() {
            self.edit(Page::Model, None, w, cx);
        } else if let Err(e) = files::prepare(
            &self.state.root,
            &self.explorer.refs,
            self.model().engine == Engine::Codex,
        ) {
            self.notice = format!("引用无效，已保留草稿 · {e:#}");
        } else {
            match self.start(text, self.bot, None) {
                Ok(()) => self.clear(w, cx),
                Err(e) => self.notice = format!("{e:#}"),
            }
        }
        cx.notify();
    }
    fn poll(&mut self, cx: &mut Context<Self>) {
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
                .enumerate()
                .position(|(i, j)| j.due(n) && !self.jobs.iter().any(|(_, k)| i == *k))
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
    fn sidebar(&self, cx: &mut Context<Self>) -> Div {
        let mut recent = col().id("recent").flex_1().overflow_y_scroll().gap(px(2.));
        for &i in &self.order {
            let t = &self.state.threads[i];
            if t.archived != self.show_archived {
                continue;
            }
            let prefix = if t.waiting {
                "待审批 · "
            } else if t.running {
                "运行中 · "
            } else {
                ""
            };
            recent = recent.child(
                btn(
                    format!("thread-{i}"),
                    format!("{prefix}{}", t.name),
                    None,
                    self.view == Page::Chat && self.current == Some(i),
                    cx,
                    move |s, w, cx| s.open(Some(i), w, cx),
                )
                .w_full(),
            )
        }
        if !self
            .state
            .threads
            .iter()
            .any(|t| t.archived == self.show_archived)
        {
            recent = recent.child(label("暂无会话").pl(px(11.)).mt_2())
        }
        let mut nav = col().gap(px(2.)).pb_3().pt_2();
        for (page, icon) in [
            (Page::Bots, I::Bot),
            (Page::Skills, I::BookOpen),
            (Page::Mcp, I::Globe),
            (Page::Jobs, I::Calendar),
            (Page::Model, I::Settings2),
        ] {
            nav = nav.child(
                btn(
                    format!("{page:?}"),
                    page.title(),
                    Some(icon),
                    self.view == page,
                    cx,
                    move |s, w, cx| {
                        if page == Page::Model {
                            s.edit(page, None, w, cx)
                        } else {
                            s.go(page)
                        }
                    },
                )
                .w_full(),
            )
        }
        let mut title = col().pt_3().pb_2().child(
            btn(
                "projects",
                "个人工作区",
                Some(I::GalleryVerticalEnd),
                self.projects.is_some(),
                cx,
                |s, _, _| {
                    if s.projects.take().is_none() {
                        match s.host.projects() {
                            Ok(list) => s.projects = Some(list),
                            Err(e) => s.notice = e.to_string(),
                        }
                    }
                },
            )
            .font_weight(FontWeight::SEMIBOLD)
            .child(gap())
            .child(symbol(I::ChevronDown)),
        );
        if let Some(projects) = &self.projects {
            let mut list = col().id("project-list").max_h(px(185.)).overflow_y_scroll();
            for (i, path) in projects.iter().enumerate() {
                let path = path.clone();
                let name = path
                    .file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy()
                    .to_string();
                list = list.child(
                    btn(
                        format!("project-{i}"),
                        name,
                        Some(I::Folder),
                        path == self.state.root,
                        cx,
                        move |s, w, cx| {
                            s.switch_root(path.clone(), w, cx);
                        },
                    )
                    .text_size(px(12.)),
                );
            }
            title = title.child(list).child(btn(
                "open-project",
                "打开文件夹",
                Some(I::FolderOpen),
                false,
                cx,
                |s, w, cx| s.choose_root(w, cx),
            ));
        }
        col()
            .w(px(212.))
            .h_full()
            .px(px(10.))
            .flex_none()
            .bg(rgb(0xf8f8f9))
            .border_r_1()
            .border_color(rgb(RULE))
            .child(title)
            .child(
                btn(
                    "new",
                    "新会话",
                    Some(I::Plus),
                    self.current.is_none() && self.view == Page::Chat,
                    cx,
                    |s, w, cx| s.open(None, w, cx),
                )
                .w_full(),
            )
            .child(
                row()
                    .mt(px(14.))
                    .pl(px(10.))
                    .child(label(if self.show_archived {
                        "已归档"
                    } else {
                        "最近会话"
                    }))
                    .child(gap())
                    .child(
                        btn(
                            "archived",
                            if self.show_archived {
                                "返回"
                            } else {
                                "归档记录"
                            },
                            None,
                            false,
                            cx,
                            |s, _, _| s.show_archived = !s.show_archived,
                        )
                        .text_size(px(12.))
                        .text_color(rgb(MUTED)),
                    ),
            )
            .child(recent)
            .child(nav.border_t_1().border_color(rgb(RULE)))
    }
    fn chat(&self, cx: &mut Context<Self>) -> Div {
        let b = &self.state.bots[self.bot];
        let configured = self.model().configured();
        let mut surface = col()
            .w_full()
            .max_w(px(810.))
            .mx_auto()
            .h_full()
            .px(px(32.))
            .pb(px(20.));
        if let Some(i) = self.current {
            let mut log = col()
                .id("conversation")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.history)
                .py(px(20.))
                .gap(px(18.));
            for (idx, t) in self.state.threads[i].turns.iter().enumerate() {
                let msg = col()
                    .w_full()
                    .flex_none()
                    .gap(px(13.))
                    .text_size(px(15.))
                    .line_height(px(25.))
                    .child(
                        div()
                            .ml_auto()
                            .max_w(relative(0.86))
                            .bg(rgb(FAINT))
                            .rounded(px(13.))
                            .px(px(15.))
                            .py(px(9.))
                            .child(t.question.clone()),
                    )
                    .when(!t.references.is_empty(), |d| {
                        d.child(label(format!("引用 · {}", t.references.join("、"))).ml_auto())
                    })
                    .child(
                        row()
                            .gap_2()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(symbol(I::Bot))
                            .child(b.name.clone()),
                    )
                    .child(
                        div()
                            .w_full()
                            .whitespace_normal()
                            .child(t.answer.trim_end().to_string()),
                    )
                    .when(!t.events.is_empty(), |d| {
                        d.child(self.events(i, idx, t, cx))
                    })
                    .when(t.status != "完成", |d| d.child(label(t.status.clone())))
                    .when(!t.answer.is_empty(), |d| {
                        d.child(
                            row()
                                .gap_1()
                                .text_color(rgb(MUTED))
                                .text_size(px(12.))
                                .child(
                                    btn(
                                        format!("copy-{idx}"),
                                        "复制",
                                        Some(I::Copy),
                                        false,
                                        cx,
                                        move |s, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                s.state.threads[i].turns[idx].answer.clone(),
                                            ));
                                            s.notice = "已复制".into()
                                        },
                                    )
                                    .text_color(rgb(MUTED))
                                    .text_size(px(12.))
                                    .w(px(76.)),
                                )
                                .when(t.status != "执行中", |d| {
                                    d.child(btn(
                                        format!("export-{idx}"),
                                        "保存为文件",
                                        Some(I::File),
                                        false,
                                        cx,
                                        move |s, _, _| s.export_turn(i, idx),
                                    ))
                                })
                                .when(!t.outputs.is_empty(), |d| {
                                    d.child(btn(
                                        format!("outputs-{idx}"),
                                        format!("{} 个产物", t.outputs.len()),
                                        None,
                                        false,
                                        cx,
                                        |s, _, _| {
                                            s.explorer.tab = Tab::Outputs;
                                            s.explorer.visible = true;
                                            s.explorer.selected = None;
                                        },
                                    ))
                                }),
                        )
                    });
                log = log.child(msg)
            }
            surface = surface.child(log);
        } else {
            surface = surface.child(
                col()
                    .flex_1()
                    .justify_center()
                    .items_center()
                    .gap(px(13.))
                    .child(
                        row()
                            .justify_center()
                            .size(px(43.))
                            .rounded(px(12.))
                            .bg(rgb(INK))
                            .text_color(rgb(WHITE))
                            .child(Icon::new(I::GalleryVerticalEnd).size(px(23.))),
                    )
                    .child(
                        div()
                            .text_size(px(23.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(if self.bot == 0 {
                                "今天想完成什么？".to_owned()
                            } else {
                                b.name.clone()
                            }),
                    )
                    .child(label(if self.bot == 0 {
                        if configured {
                            "输入需求，或从工作区选择文件作为引用。"
                        } else {
                            "先配置模型，再和下方的助手开始对话。"
                        }
                        .to_string()
                    } else {
                        b.instructions.chars().take(48).collect()
                    })),
            );
        }
        if self.current.is_some_and(|i| self.state.threads[i].archived) {
            return surface.child(label("该会话已归档。点击上方「恢复」可继续对话。"));
        }
        if self.pick {
            let mut menu = col()
                .id("pick")
                .max_h(px(166.))
                .overflow_y_scroll()
                .bg(rgb(WHITE))
                .border_1()
                .border_color(rgb(RULE))
                .rounded(px(10.))
                .p_1()
                .mb(px(6.));
            for (i, item) in self.state.bots.iter().enumerate() {
                menu = menu.child(btn(
                    format!("bot-{i}"),
                    item.name.clone(),
                    Some(I::Bot),
                    i == self.bot,
                    cx,
                    move |s, _, _| {
                        if s.bot != i {
                            s.bot = i;
                            s.current = None;
                            s.show_archived = false;
                        }
                        s.pick = false
                    },
                ))
            }
            surface = surface.child(menu)
        }
        let mut bar = row().flex_wrap().gap(px(4.)).text_size(px(12.)).child(
            btn(
                "picker",
                b.name.clone(),
                Some(I::Bot),
                self.pick,
                cx,
                |s, _, _| {
                    s.picker = None;
                    s.pick = !s.pick
                },
            )
            .max_w(px(136.))
            .child(symbol(I::ChevronDown)),
        );
        bar = self.inference_bar(bar, cx);
        if self
            .state
            .servers
            .iter()
            .any(|s| s.enabled && b.servers.contains(&s.name))
        {
            bar = bar.child(btn(
                "call",
                "工具",
                Some(I::Globe),
                false,
                cx,
                |s, w, cx| s.edit(Page::Tool, None, w, cx),
            ))
        }
        bar = bar.child(gap());
        if self.busy.is_some() || self.running() {
            bar = bar.child(solid(btn(
                "stop",
                if self.busy.as_ref().is_some_and(|a| a.server.is_some()) {
                    "停止等待"
                } else {
                    "停止"
                },
                Some(I::Close),
                false,
                cx,
                |s, _, _| s.stop("已停止"),
            )))
        } else {
            bar = bar.child(solid(btn(
                "send",
                if configured { "发送" } else { "配置模型" },
                Some(if configured { I::ArrowUp } else { I::Settings2 }),
                false,
                cx,
                |s, w, cx| {
                    if !s.model().configured() {
                        s.edit(Page::Model, None, w, cx)
                    } else {
                        s.send(w, cx)
                    }
                },
            )))
        }
        surface
            .child(
                col()
                    .w_full()
                    .bg(rgb(WHITE))
                    .border_1()
                    .border_color(rgb(0xdadcdf))
                    .rounded(px(16.))
                    .shadow_sm()
                    .p(px(10.))
                    .gap(px(8.))
                    .when(!self.explorer.refs.is_empty(), |d| {
                        d.child(self.references(cx))
                    })
                    .child(
                        Input::new(&self.composer)
                            .appearance(false)
                            .bordered(false)
                            .focus_bordered(false),
                    )
                    .child(bar),
            )
            .child(
                row()
                    .mt(px(8.))
                    .gap(px(8.))
                    .child(
                        label(if configured {
                            self.model().label()
                        } else {
                            "未连接模型".to_string()
                        })
                        .max_w(relative(0.5))
                        .truncate(),
                    )
                    .child(gap())
                    .child(label(if cfg!(target_os = "macos") {
                        "⌘ Enter 发送 · Enter 换行"
                    } else {
                        "Ctrl Enter 发送 · Enter 换行"
                    })),
            )
    }
    fn submit_page(&self, f: &Form, cx: &mut Context<Self>) -> Div {
        let topic = match self.view {
            Page::Bots => "给 Bot 分配职责、技能和可手动调用的工具。修改后需重新开启关联任务。",
            Page::Skills => "导入本地 SKILL.md 的文字说明，不运行脚本。启用前请核对来源和正文。",
            Page::Mcp => {
                "远程填写 HTTPS 地址，旧版使用 sse+ 前缀。本机填程序与参数组成的 JSON 数组。测试将实际访问服务或启动本机程序，请只使用可信来源，勿在地址或参数中放入密钥。"
            }
            Page::Model => {
                "最近 16 轮对话、已绑定的技能与本次引用会发给所选引擎。切换前请检查会话内容。"
            }
            Page::Jobs => "应用运行时按本地时间触发，每次新建只读会话。保存后请手动开启。",
            _ => "将直接向选定服务提交参数。执行前请确认工具和操作范围。",
        };
        let mut content = col().gap(px(15.)).child(label(topic));
        if self.view == Page::Model {
            let mut engines = row().gap_2();
            for (label, engine) in [
                ("Codex", Engine::Codex),
                ("DeepSeek Harness", Engine::Dsh),
                ("兼容 API", Engine::Http),
                ("ACP", Engine::Acp),
            ] {
                engines = engines.child(
                    btn(
                        label,
                        label,
                        None,
                        engine == f.engine,
                        cx,
                        move |s, w, cx| {
                            let f = s.form.as_mut().unwrap();
                            if f.engine != engine {
                                f.engine = engine;
                                f.writable = false;
                                for i in [1, 3] {
                                    f.fields[i].1.update(cx, |v, cx| v.set_value("", w, cx));
                                }
                            }
                        },
                    )
                    .border_1()
                    .border_color(rgb(RULE)),
                );
            }
            content = content.child(engines);
            if f.engine == Engine::Acp {
                content = content.child(label(
                    "使用启动参数 --acp 指定的程序。访问权限由该程序控制，仅限手动运行。",
                ));
            } else if f.engine == Engine::Dsh {
                content=content.child(label("使用 dsh 的 headless 配置与模型。请预先配置 DEEPSEEK_API_KEY，仅打开可信目录。可指定 dsh 程序或官方 npm 包入口。"));
            } else if f.engine == Engine::Codex {
                content=content.child(label("使用本机 Codex 登录。模型留空沿用 CLI 默认值。只打开可信目录，Codex 可能加载独立配置的工具。"));
            }
        }
        for (i, (name, v)) in f.fields.iter().enumerate() {
            let mut caption = *name;
            if self.view == Page::Model {
                if f.engine == Engine::Acp {
                    continue;
                }
                if f.engine != Engine::Http {
                    if i == 0 || i == 2 || i == 1 && f.engine == Engine::Dsh {
                        continue;
                    }
                    if i == 1 {
                        caption = "模型名称 · 可留空";
                    }
                } else if i == 3 {
                    continue;
                }
            }
            content = content.child(col().gap(px(6.)).child(caption).child(Input::new(v)));
        }
        if self.view == Page::Model && matches!(f.engine, Engine::Codex | Engine::Dsh) {
            content = content
                .child(
                    row()
                        .gap_2()
                        .child(label("权限"))
                        .child(btn("read", "只读", None, !f.writable, cx, |s, _, _| {
                            s.form.as_mut().unwrap().writable = false
                        }))
                        .child(btn(
                            "write",
                            "工作区可写",
                            None,
                            f.writable,
                            cx,
                            |s, _, _| s.form.as_mut().unwrap().writable = true,
                        )),
                )
                .child(label(format!(
                    "{} · 定时任务始终只读",
                    self.state.root.display()
                )));
        }
        if self.view == Page::Jobs {
            let root = f
                .editing
                .map(|i| &self.state.jobs[i].root)
                .unwrap_or(&self.state.root);
            content = content.child(label(format!(
                "工作区 · {}。只保存指令，不包含当前引用。",
                root.display()
            )));
        }
        if self.view == Page::Bots {
            for (skills, caption) in [(true, "技能"), (false, "MCP 连接")] {
                let items = if skills {
                    self.state
                        .skills
                        .iter()
                        .map(|s| (&s.name, s.enabled))
                        .collect::<Vec<_>>()
                } else {
                    self.state
                        .servers
                        .iter()
                        .map(|s| (&s.name, s.enabled))
                        .collect()
                };
                let mut options = row().gap(px(6.)).flex_wrap();
                if items.is_empty() {
                    options = options.child(label("尚未添加"))
                }
                for (idx, (name, on)) in items.into_iter().enumerate() {
                    let picked = if skills {
                        f.skills.contains(name)
                    } else {
                        f.servers.contains(name)
                    };
                    let n = name.clone();
                    options = options.child(
                        btn(
                            format!("c{skills}{idx}"),
                            format!("{name}{}", if on { "" } else { " · 停用" }),
                            Some(if picked { I::Check } else { I::Plus }),
                            picked,
                            cx,
                            move |this, _, _| {
                                let f = this.form.as_mut().unwrap();
                                if !on && !picked {
                                    this.notice = "请先在管理列表中启用".into();
                                    return;
                                }
                                switch(
                                    if skills {
                                        &mut f.skills
                                    } else {
                                        &mut f.servers
                                    },
                                    &n,
                                )
                            },
                        )
                        .border_1()
                        .border_color(rgb(RULE)),
                    )
                }
                content = content.child(col().gap_1().child(caption).child(options))
            }
        } else if self.view == Page::Jobs {
            let mut bots = row().flex_wrap().gap_1();
            for (i, b) in self.state.bots.iter().enumerate() {
                bots = bots.child(btn(
                    format!("assign-{i}"),
                    b.name.clone(),
                    Some(I::Bot),
                    f.bot == i,
                    cx,
                    move |s, _, _| s.form.as_mut().unwrap().bot = i,
                ))
            }
            let mut when = row().gap_1();
            for (i, period) in PERIODS.iter().enumerate() {
                when = when.child(btn(
                    format!("period{i}"),
                    *period,
                    None,
                    i == f.period,
                    cx,
                    move |s, _, _| s.form.as_mut().unwrap().period = i,
                ))
            }
            content = content
                .child(row().gap_3().child(label("重复")).child(when))
                .child(col().gap_1().child(label("执行 Bot")).child(bots))
        } else if self.view == Page::Tool {
            let b = &self.state.bots[self.bot];
            for (i, s) in self.state.servers.iter().enumerate() {
                if s.enabled && b.servers.contains(&s.name) {
                    let mut choices = row().flex_wrap().gap_1().child(label(s.name.clone()));
                    for (j, t) in s.tools.iter().enumerate() {
                        let tool = t.clone();
                        let server = s.name.clone();
                        choices = choices.child(
                            btn(
                                format!("tool-{i}-{j}"),
                                t.clone(),
                                None,
                                f.val(0, cx) == s.name && f.val(1, cx) == *t,
                                cx,
                                move |desk, w, cx| {
                                    let Some(f) = desk.form.as_ref() else { return };
                                    f.fields[0]
                                        .1
                                        .update(cx, |v, cx| v.set_value(server.clone(), w, cx));
                                    f.fields[1]
                                        .1
                                        .update(cx, |v, cx| v.set_value(tool.clone(), w, cx));
                                    f.fields[2].1.update(cx, |v, cx| v.focus(w, cx));
                                },
                            )
                            .max_w(px(300.))
                            .border_1()
                            .border_color(rgb(RULE)),
                        );
                    }
                    content = content.child(choices);
                }
            }
        }
        let p = self.view;
        let caption = match p {
            Page::Mcp => "测试并添加",
            Page::Tool => "确认调用",
            Page::Skills => "导入说明",
            _ => "保存",
        };
        content = content.child(
            row()
                .gap_2()
                .justify_end()
                .child(btn("cancel", "返回", None, false, cx, move |s, _, _| {
                    s.go(if matches!(p, Page::Tool | Page::Model) {
                        Page::Chat
                    } else {
                        p
                    })
                }))
                .when(
                    self.busy.as_ref().is_some_and(|a| a.server.is_some()),
                    |d| {
                        d.child(btn(
                            "abort-mcp",
                            "停止等待",
                            None,
                            false,
                            cx,
                            |s, _, _| s.stop("已停止"),
                        ))
                    },
                )
                .child(solid(btn(
                    "submit",
                    caption,
                    None,
                    false,
                    cx,
                    |s, w, cx| {
                        if let Err(e) = s.commit(cx) {
                            s.notice = format!("{e:#}")
                        } else if s.view == Page::Model {
                            s.open(None, w, cx);
                            s.notice =
                                "新会话已应用引擎配置。历史会话保留原设置，定时任务需重新启用。"
                                    .into();
                        }
                    },
                ))),
        );
        if !self.tool_output.is_empty() {
            content = content.child(
                div()
                    .bg(rgb(FAINT))
                    .rounded_md()
                    .p_3()
                    .child(self.tool_output.clone()),
            )
        }
        content
    }
    fn manager(&self, cx: &mut Context<Self>) -> Div {
        let p = self.view;
        let mut content = col()
            .w_full()
            .max_w(px(810.))
            .mx_auto()
            .gap(px(9.))
            .px(px(30.))
            .py(px(29.));
        let add = match p {
            Page::Bots => "新建 Bot",
            Page::Skills => "导入技能",
            Page::Mcp => "添加连接",
            Page::Jobs => "新建任务",
            _ => "",
        };
        let head = if let Some(f) = &self.form {
            if f.editing.is_some() {
                if p == Page::Jobs {
                    "编辑任务"
                } else {
                    "编辑 Bot"
                }
            } else if !add.is_empty() {
                add
            } else {
                p.title()
            }
        } else {
            p.title()
        };
        content = content.child(row().mb(px(12.)).child(heading(head)).child(gap()).when(
            self.form.is_none(),
            |d| {
                d.child(solid(btn(
                    "add",
                    add,
                    Some(I::Plus),
                    false,
                    cx,
                    move |s, w, cx| s.edit(p, None, w, cx),
                )))
            },
        ));
        if let Some(f) = &self.form {
            return content.child(self.submit_page(f, cx));
        }
        let list: Vec<(String, String, bool, I)> = match p {
            Page::Bots => self
                .state
                .bots
                .iter()
                .map(|b| {
                    (
                        b.name.clone(),
                        format!("{} 项技能    {} 个连接", b.skills.len(), b.servers.len()),
                        false,
                        I::Bot,
                    )
                })
                .collect(),
            Page::Skills => self
                .state
                .skills
                .iter()
                .map(|b| (b.name.clone(), b.summary.clone(), b.enabled, I::BookOpen))
                .collect(),
            Page::Mcp => self
                .state
                .servers
                .iter()
                .map(|b| {
                    (
                        b.name.clone(),
                        format!(
                            "{}　{} 个工具",
                            if b.address.starts_with('[') {
                                "stdio"
                            } else if b.address.starts_with("sse+") {
                                "HTTP + SSE"
                            } else {
                                "Streamable HTTP"
                            },
                            b.tools.len()
                        ),
                        b.enabled,
                        I::Globe,
                    )
                })
                .collect(),
            Page::Jobs => self
                .state
                .jobs
                .iter()
                .map(|j| {
                    (
                        j.name.clone(),
                        format!(
                            "{}　{} {}　{}",
                            self.state.bots[j.bot].name, PERIODS[j.period], j.time, j.status
                        ),
                        j.active,
                        I::Calendar,
                    )
                })
                .collect(),
            _ => vec![],
        };
        if list.is_empty() {
            content = content.child(label(if p == Page::Jobs {
                "还没有任务。可以在会话里将一条指令设为定时任务。"
            } else {
                "添加已有的本机或远程 MCP 服务，测试连接后再分配给 Bot。"
            }))
        }
        for (i, (name, summary, on, ic)) in list.into_iter().enumerate() {
            let mut line = row()
                .gap(px(9.))
                .py(px(12.))
                .border_b_1()
                .border_color(rgb(RULE))
                .child(symbol(ic))
                .child(
                    col()
                        .gap(px(4.))
                        .min_w_0()
                        .flex_1()
                        .child(div().truncate().font_weight(FontWeight::MEDIUM).child(name))
                        .child(label(summary).truncate()),
                );
            if p == Page::Bots {
                line = line.child(btn(
                    format!("use{i}"),
                    "对话",
                    None,
                    false,
                    cx,
                    move |s, w, cx| {
                        s.bot = i;
                        s.open(None, w, cx)
                    },
                ))
            }
            if matches!(p, Page::Bots | Page::Jobs) {
                line = line.child(btn(
                    format!("edit-{i}"),
                    "编辑",
                    None,
                    false,
                    cx,
                    move |s, w, cx| s.edit(p, Some(i), w, cx),
                ))
            } else {
                line = line.child(btn(
                    format!("details{i}"),
                    "查看",
                    None,
                    false,
                    cx,
                    move |s, _, _| {
                        s.tool_output = if p == Page::Skills {
                            s.state.skills[i].body.clone()
                        } else {
                            s.state.servers[i].tools.join("  ·  ")
                        }
                    },
                ))
            }
            if p != Page::Bots {
                line = line.child(
                    btn(
                        format!("toggle-{i}"),
                        if on { "停用" } else { "启用" },
                        None,
                        false,
                        cx,
                        move |s, _, _| {
                            if s.busy.is_some() {
                                s.notice = "当前有任务运行，请稍后重试".into();
                                return;
                            }
                            match p {
                                Page::Skills => {
                                    s.state.skills[i].enabled = !on;
                                    if on {
                                        for j in &mut s.state.jobs {
                                            if s.state.bots[j.bot]
                                                .skills
                                                .contains(&s.state.skills[i].name)
                                            {
                                                j.set_active(false);
                                                j.status = "技能已停用".into()
                                            }
                                        }
                                    }
                                }
                                Page::Mcp => s.state.servers[i].enabled = !on,
                                Page::Jobs => {
                                    if !on && s.state.model.engine == Engine::Acp {
                                        s.notice = "ACP 不支持无人值守任务".into();
                                        return;
                                    }
                                    if !on && !s.state.model.configured() {
                                        s.notice = "请先在模型设置中配置服务".into();
                                        return;
                                    }
                                    s.state.jobs[i].set_active(!on)
                                }
                                _ => {}
                            }
                            s.save()
                        },
                    )
                    .border_1()
                    .border_color(rgb(RULE)),
                )
            }
            content = content.child(line)
        }
        if !self.tool_output.is_empty() {
            content = content.child(
                col()
                    .p_3()
                    .gap_2()
                    .bg(rgb(FAINT))
                    .rounded_md()
                    .child(
                        btn(
                            "fold",
                            "收起",
                            Some(I::ChevronUp),
                            false,
                            cx,
                            |s, _, _| s.tool_output.clear(),
                        )
                        .w(px(82.)),
                    )
                    .child(self.tool_output.clone()),
            )
        }
        content
    }
}
impl Render for Desk {
    fn render(&mut self, win: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = if self.view == Page::Chat {
            self.current
                .map(|i| self.state.threads[i].name.clone())
                .unwrap_or_else(|| "新会话".into())
        } else {
            "个人工作区".into()
        };
        let panel = self.explorer.visible && self.view == Page::Chat;
        let small = win.viewport_size().width < px(1010.);
        let top = row()
            .flex_none()
            .h(px(53.))
            .px(px(14.))
            .gap_2()
            .border_b_1()
            .border_color(rgb(RULE))
            .child(btn(
                "sidebar",
                "",
                Some(I::PanelLeft),
                false,
                cx,
                move |s, _, _| {
                    if small && panel {
                        s.explorer.visible = false;
                        s.sidebar = true;
                    } else {
                        s.sidebar = !s.sidebar
                    }
                },
            ))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(gap())
            .child(
                if self.view == Page::Chat {
                    btn(
                        "schedule",
                        "设为定时任务",
                        Some(I::Calendar),
                        false,
                        cx,
                        |s, w, cx| s.edit(Page::Jobs, None, w, cx),
                    )
                } else {
                    btn(
                        "home",
                        "回到会话",
                        Some(I::ArrowLeft),
                        false,
                        cx,
                        |s, _, _| s.go(Page::Chat),
                    )
                }
                .text_color(rgb(MUTED))
                .text_size(px(12.)),
            );
        let top = top.when(self.view == Page::Chat && !self.running(), |d| {
            d.when_some(self.current, |d, i| {
                let archived = self.state.threads[i].archived;
                d.child(
                    btn(
                        "archive",
                        if archived { "恢复" } else { "归档" },
                        None,
                        false,
                        cx,
                        move |s, w, cx| match s.host.archive(&s.state.threads[i].id, !archived) {
                            Ok(()) => {
                                s.show_archived = false;
                                s.open(if archived { Some(i) } else { None }, w, cx)
                            }
                            Err(e) => s.notice = e.to_string(),
                        },
                    )
                    .text_color(rgb(MUTED))
                    .text_size(px(12.)),
                )
            })
        });
        let top = top.when(self.view == Page::Chat && !panel, |d| {
            d.child(
                btn(
                    "show-panel",
                    "工作区",
                    Some(I::PanelRight),
                    false,
                    cx,
                    |s, _, _| {
                        s.explorer.visible = true;
                        s.explorer.reload(&s.state.root)
                    },
                )
                .text_size(px(12.)),
            )
        });
        let mut main = col().h_full().min_w_0().flex_1().child(top);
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
            main = main.child(div().flex_1().min_h_0().child(self.chat(cx)))
        } else {
            main = main.child(
                div()
                    .id(SharedString::from(format!(
                        "page-{:?}-{}",
                        self.view,
                        self.form.is_some()
                    )))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(self.manager(cx)),
            )
        }
        row()
            .size_full()
            .font_family(FONT)
            .text_size(px(14.))
            .text_color(rgb(INK))
            .bg(rgb(WHITE))
            .when(self.sidebar && !(small && panel), |d| {
                d.child(self.sidebar(cx))
            })
            .child(main)
            .when(panel, |d| d.child(self.right_panel(cx)))
    }
}
pub fn run(host: Arc<Workbench>, dir: PathBuf, project: String, smoke: bool) -> Result<()> {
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
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                move |win, cx| {
                    cx.activate(true);
                    let desk = cx.new(|cx| {
                        let mut desk = Desk::new(host, dir, state, win, cx);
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
