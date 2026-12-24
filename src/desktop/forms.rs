//! Configuration editors and validation. Only commit confirmed changes.
use super::*;

pub(super) struct Form {
    engine: Engine,
    writable: bool,
    pub(super) fields: Vec<(&'static str, Entity<InputState>)>,
    pub(super) editing: Option<usize>,
    pub(super) specialist: Option<String>,
    pub(super) bot: usize,
    period: usize,
    skills: Vec<String>,
    servers: Vec<String>,
}
impl Form {
    fn val(&self, i: usize, cx: &App) -> String {
        self.fields[i].1.read(cx).value().trim().to_string()
    }
}

fn key_ok(name: &str) -> bool {
    name.len() <= 80
        && name
            .bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
}

impl Desk {
    pub(super) fn edit_specialist(&mut self, bot: &Bot, w: &mut Window, cx: &mut Context<Self>) {
        self.edit(Page::Bots, None, w, cx);
        if let Some(f) = &mut self.form {
            f.specialist = Some(bot.name.clone());
            f.fields.truncate(1);
            f.fields[0] = (
                "职责、沟通风格与工作方式",
                field(&bot.instructions, "描述专职助手的分工", 5, w, cx),
            );
            f.fields[0].1.update(cx, |v, cx| v.focus(w, cx));
        }
    }

    pub(super) fn edit(
        &mut self,
        p: Page,
        index: Option<usize>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.go(p);
        let mut f = Form {
            engine: self.state.model.engine,
            writable: self.state.model.writable,
            fields: vec![],
            editing: index,
            specialist: None,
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
                    "职责、沟通风格与工作方式",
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
                match agent_one::directives::Directives::draft_bot(&self.state, &draft, self.bot) {
                    Ok(bot) => f.bot = bot,
                    Err(e) => {
                        self.go(Page::Chat);
                        self.notice = e.to_string();
                        return;
                    }
                }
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
            Page::Chat | Page::Runs => {}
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
                if let Some(role) = &f.specialist {
                    self.host.save_specialist(&s.root, role, &name)?;
                    self.form = None;
                    self.notice = "助手职责已更新，将用于下一次分工。".into();
                    return Ok(());
                }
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
                    receipt: None,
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
                    ensure!(s.jobs[i].receipt.is_none(), "请等待该任务运行结束后再编辑");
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
                    let allowed = &s.bots.get(f.bot).context("找不到 Bot")?.servers;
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
    pub(super) fn submit_page(&self, f: &Form, cx: &mut Context<Self>) -> Div {
        let topic = match self.view {
            Page::Bots if f.specialist.is_some() => {
                "本项目的专职助手由管家按需创建。编辑职责不会授予新权限。"
            }
            Page::Bots if f.editing == Some(0) => {
                "全局管家负责分工、跟进和汇报。可修改名称、沟通风格和工作方式。"
            }
            Page::Bots => "给专职助手分配职责、技能和可手动调用的工具。修改后需重新开启关联任务。",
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
            let mut control = row()
                .gap_1()
                .child(div().min_w_0().flex_1().child(Input::new(v)));
            if self.view == Page::Model && i == 3 || self.view == Page::Skills && i == 0 {
                control = control.child(icon_button(
                    "pick-path",
                    "选择文件",
                    I::File,
                    cx,
                    move |s, w, cx| s.browse_field(i, false, w, cx),
                ));
                if self.view == Page::Skills {
                    control = control.child(icon_button(
                        "pick-dir",
                        "选择技能目录",
                        I::FolderOpen,
                        cx,
                        move |s, w, cx| s.browse_field(i, true, w, cx),
                    ));
                }
            }
            content = content.child(col().gap(px(6.)).child(caption).child(control));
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
        if self.view == Page::Bots && f.specialist.is_none() {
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
            let b = &self.state.bots[f.bot];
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
}
