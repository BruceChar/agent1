"use strict";

const $ = id => document.getElementById(id);
const token = location.hash.slice(1) || sessionStorage.getItem("access");
if (token) {
  sessionStorage.setItem("access", token);
  history.replaceState(null, "", "/");
}
const el = (tag, cls, text) => {
  const node = document.createElement(tag);
  if (cls) node.className = cls;
  if (text !== undefined) node.textContent = text;
  return node;
};
function icon(name) {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  const use = document.createElementNS(ns, "use");
  use.setAttribute("href", "#icon-" + name);
  svg.append(use);
  return svg;
}
function button(text, cls, fn) {
  const b = el("button", cls, text);
  b.type = "button";
  b.onclick = () => Promise.resolve().then(fn).catch(report);
  return b;
}
let alertTimer;
function report(e) {
  if ($("modal").open) {
    $("dialog-error").textContent = e.message;
    return;
  }
  $("toast").textContent = e.message;
  $("toast").hidden = false;
  clearTimeout(alertTimer);
  alertTimer = setTimeout(() => $("toast").hidden = true, 5200);
}

async function api(path, data, signal) {
  const response = await fetch("/api/" + path, {
    method: data ? "POST" : "GET",
    headers: {"X-Agent-One": token || "", "Content-Type": "application/json"},
    body: data ? JSON.stringify(data) : undefined, signal
  });
  if (response.status === 403) throw Error("访问链接已失效，请使用本次启动时的完整链接");
  if (!response.ok) {
    const msg = await response.text();
    let detail;
    try { detail = JSON.parse(msg).error; } catch { detail = msg; }
    throw Error(detail || "操作失败");
  }
  return response.json();
}

const narrow = matchMedia("(max-width:730px)");
const compact = matchMedia("(max-width:1060px)");
function panels() {
  document.body.classList.toggle("no-left", narrow.matches);
  document.body.classList.toggle("no-right", compact.matches);
  $("right").classList.toggle("on", !compact.matches);
}
panels();
compact.onchange = narrow.onchange = panels;
$("left").onclick = () => document.body.classList.toggle("no-left");
$("right").onclick = $("close-right").onclick = () => {
  $("right").classList.toggle("on", !document.body.classList.toggle("no-right"));
  if ($("right").classList.contains("on")) refreshGit();
};
document.querySelector("main").addEventListener("pointerdown", e => {
  if (narrow.matches && !e.target.closest("#left")) document.body.classList.add("no-left");
});

let state = {projects: [], sessions: [], adapters: [], messages: [], queue: []};
let project = "", session = "", agent = "", model = "", sending = false;
let syncController, gitCounter = 0, lastGit = "", lastHistory = "";
const drafts = new Map(), collapsed = new Set();
const current = () => state.sessions.find(s => s.id === session);
const sessionsFor = pid => state.sessions.filter(s => s.project === pid && !s.archived);
const draftId = () => session || project;
const control = (action, sid = session) => api("sessions/" + sid + "/control", action);
const elapsed = t => {
  const n = Math.max(0, Date.now() / 1000 - t);
  if (n < 60) return "刚刚";
  if (n < 3600) return Math.floor(n / 60) + "m";
  if (n < 86400) return Math.floor(n / 3600) + "h";
  return Math.floor(n / 86400) + "d";
};

function select(pid, sid = "") {
  drafts.set(draftId(), $("prompt").value);
  project = pid;
  session = sid;
  collapsed.delete(pid);
  $("prompt").value = drafts.get(draftId()) || "";
  state.messages = [];
  state.queue = [];
  lastHistory = "";
  if (narrow.matches) document.body.classList.add("no-left");
  render();
  sync();
  $("prompt").focus();
}

async function sync() {
  syncController?.abort();
  const controller = syncController = new AbortController();
  const signal = controller.signal;
  let since;
  while (!signal.aborted) {
    try {
      const q = new URLSearchParams({session});
      if (since) q.set("since", since);
      const next = await api("state?" + q, null, signal);
      if (signal.aborted) return;
      if (next) {
        state = next;
        if (!agent) agent = next.adapters[0]?.id;
        since = next.revision;
        if (!project) project = next.initial_project;
        if (session && (!current() || current().archived)) return select(project);
        render();
      }
      $("status").textContent = "已连接";
      document.querySelector(".connection i").classList.add("ok");
    } catch (e) {
      if (signal.aborted) return;
      $("status").textContent = "连接中断";
      document.querySelector(".connection i").classList.remove("ok");
      report(e);
      await new Promise(resolve => setTimeout(resolve, 3000));
      since = null;
    }
  }
}

function sidebar() {
  const query = $("filter").value.trim().toLowerCase();
  const nav = document.createDocumentFragment();
  for (const p of state.projects) {
    const items = sessionsFor(p.id).filter(s => (s.title + " " + p.name).toLowerCase().includes(query));
    if (query && !items.length && !p.name.toLowerCase().includes(query)) continue;
    const folded = collapsed.has(p.id) && !query;
    const folder = button("", "folder" + (folded ? " collapsed" : ""), () => {
      if (p.id !== project || session) return select(p.id);
      if (folded) collapsed.delete(p.id); else collapsed.add(p.id);
      sidebar();
    });
    folder.title = p.path;
    folder.append(icon("folder"), el("span", "", p.name), icon("down"));
    nav.append(folder);
    if (folded) continue;
    if (!items.length) nav.append(el("div", "note", "暂无会话"));
    for (const s of items) {
      const row = button("", "session" + (s.id === session ? " active" : ""), () => select(p.id, s.id));
      row.title = s.title;
      row.append(s.running ? el("i", "dot " + (s.waiting ? "waiting" : "busy")) : icon("chat"),
        el("span", "", s.title), el("small", "", s.waiting ? "待审批" : s.queued ? (s.running ? "排队 " : "暂停 ") + s.queued : elapsed(s.updated)));
      nav.append(row);
    }
  }
  if (!nav.childNodes.length && query) nav.append(el("div", "note", "未找到会话"));
  $("projects").replaceChildren(nav);
  $("archive-count").textContent = state.sessions.filter(s => s.archived).length || "";
}

function composer() {
  const s = current();
  const selected = s?.adapter || agent;
  const desc = state.adapters.find(a => a.id === selected);
  const disabled = sending || !desc || !project;
  const options = [...state.adapters];
  if (s && !desc) options.push({id: selected, name: selected.toUpperCase()});
  if ($("agent").dataset.ids !== JSON.stringify(options)) {
    $("agent").replaceChildren(...options.map(a => new Option(a.name, a.id)));
    $("agent").dataset.ids = JSON.stringify(options);
  }
  $("agent").value = selected;
  $("agent").disabled = !!session || sending;
  $("model").hidden = !desc?.model_selection;
  $("model").disabled = !!session || sending;
  $("model").querySelector("span").textContent = (s ? s.model : model) || "默认模型";
  $("access").replaceChildren(icon("shield"), document.createTextNode(desc?.access || "此 Agent 未配置"));
  $("stop").hidden = !s?.running;
  $("stop").onclick = () => control({action:"cancel", request_id:s.active_request}, s.id).catch(report);
  $("submit").hidden = !!s?.running && !$("prompt").value.trim();
  $("submit").title = s?.running ? "加入队列 (Enter)" : "发送 (Enter)";
  $("submit").disabled = disabled || !$("prompt").value.trim() || !!state.queue[0]?.paused;
}

function renderQueue(s) {
  const list = $("queue");
  list.hidden = !state.queue.length;
  list.replaceChildren(...state.queue.map(({text, paused, reason, request_id}, index) => {
    const row = el("div");
    const caption = el("span", "", (paused ? "已暂停 " : "排队 ") + (index + 1) + " · " + text);
    caption.title = text;
    row.append(caption);
    const change = action => control({action, request_id}, s.id);
    if (paused && !index) {
      const resume = button("继续队列", "plain", () => change("resume"));
      resume.title = reason || "继续";
      row.append(resume);
    }
    row.append(button("移除", "plain", () => change("remove")));
    return row;
  }));
}

function richText(node, text) {
  text.split(/\x60\x60\x60/).forEach((part, i) => {
    if (i % 2) {
      node.append(el("pre", "", part.replace(/^\w*\n/, "").trimEnd()));
      return;
    }
    const re = /(\x60[^\x60\n]+\x60|\*\*[^*\n]+\*\*|^#{1,5} .+$)/gm;
    for (const chunk of part.split(re)) {
      if (/^\x60.+\x60$/.test(chunk)) node.append(el("code", "", chunk.slice(1,-1)));
      else if (/^\*\*.+\*\*$/.test(chunk)) node.append(el("strong", "", chunk.slice(2,-2)));
      else if (/^#{1,5} /.test(chunk)) node.append(el("strong", "", chunk.replace(/^#+ /, "")));
      else node.append(document.createTextNode(chunk));
    }
  });
}

function renderHistory(s) {
  const list = $("history");
  const stick = !lastHistory || list.scrollHeight - list.scrollTop - list.clientHeight < 80;
  const nextKey = JSON.stringify([session, state.messages, s?.running, s?.waiting]);
  if (lastHistory === nextKey) return;
  lastHistory = nextKey;
  const opened = new Set([...list.querySelectorAll("details[open]")].map(n => n.dataset.id));
  const content = document.createDocumentFragment();
  for (const m of state.messages) {
    const row = el(m.kind === "tool" ? "details" : "div", "message " + m.kind);
    row.dataset.id = m.id;
    row.title = new Date(m.created * 1000).toLocaleString();
    if (m.kind === "assistant") {
      const author = el("div", "author", state.adapters.find(a => a.id === s?.adapter)?.name || s?.adapter);
      author.prepend(icon("brand"));
      row.append(author);
      richText(row, m.text);
    } else if (m.kind === "tool") {
      row.open = opened.has(m.id);
      const summary = el("summary", "", (m.title || "工具调用") + (m.status ? " · " + m.status : ""));
      row.append(summary, el("pre", "", m.text || "暂无输出"));
    } else if (m.kind === "permission") {
      const status = {allowed: "已允许", denied: "已拒绝", expired: "已失效", pending: "需要审批"};
      row.append(el("strong", "", status[m.status] + " · " + m.title), el("pre", "", m.text || "未提供更多信息"));
      if (m.status === "pending") {
        const decide = allow => control({action:"decide", request:m.id, request_id:s.active_request, allow}, s.id);
        if (m.can_allow) row.append(button("仅允许本次", "primary", () => decide(true)));
        row.append(button("拒绝", "secondary", () => decide(false)));
      }
    } else row.textContent = m.text;
    content.append(row);
  }
  if (s?.running) {
    const activity = el("div", "running", s.waiting ? " 等待审批" : " 正在执行…");
    activity.prepend(el("i", s.waiting ? "dot waiting" : "dot busy"));
    content.append(activity);
  }
  list.replaceChildren(content);
  if (stick) list.scrollTop = list.scrollHeight;
}

function render() {
  const p = state.projects.find(p => p.id === project);
  const s = current();
  $("open-first").hidden = !!project;
  $("compose-area").hidden = !project;
  if (!project) {
    $("worktree").disabled = true;
    $("branch").textContent = "尚未选择项目";
  }
  $("welcome").textContent = project ? "开始新会话" : "选择一个项目开始";
  $("path").parentElement.hidden = !project;
  $("project").textContent = p?.name || "项目";
  $("project").title = p?.path || "";
  $("title").textContent = s?.title || "新会话";
  $("path").textContent = p?.path || "";
  $("path").title = p?.path || "";
  $("archive-button").hidden = !session;
  $("archive-button").disabled = !!s?.running || !!s?.queued;
  $("workspace").classList.toggle("empty", !state.messages.length && !s?.running);
  sidebar();
  composer();
  renderQueue(s);
  renderHistory(s);
  const gitKey = project + state.sessions.filter(t => t.project === project && t.running).map(t => t.id).join();
  if (project && gitKey !== lastGit) {
    lastGit = gitKey;
    refreshGit();
  }
}

function modal(title, type = "") {
  $("modal").className = type;
  $("dialog-title").textContent = title;
  $("dialog-error").textContent = "";
  $("dialog-body").replaceChildren();
  $("modal").showModal();
  return $("dialog-body");
}
function ask(title, hint, placeholder, value, label, save) {
  const body = modal(title);
  const form = el("form");
  const input = el("input");
  input.placeholder = placeholder;
  input.value = value;
  input.setAttribute("aria-label", title);
  const confirm = el("button", "primary", label);
  form.append(el("p", "", hint), input, confirm);
  body.append(form);
  input.focus();
  form.onsubmit = async e => {
    e.preventDefault();
    confirm.disabled = true;
    try {
      await save(input.value.trim());
      $("modal").close();
    } catch (err) { report(err); }
    finally { confirm.disabled = false; }
  };
}
async function showDiff(path) {
  const body = modal(path, "patch");
  const view = el("pre", "", "读取中…");
  body.append(view);
  const result = await api("projects/" + project + "/diff?path=" + encodeURIComponent(path));
  view.textContent = "";
  for (const line of (result.diff || "相对 HEAD 没有内容变化").split("\n")) {
    const cls = line.startsWith("+") ? "add" : line.startsWith("-") ? "del" : line.startsWith("@@") ? "hunk" : "";
    view.append(el("span", cls, line || " "));
  }
}

async function refreshGit() {
  const request = ++gitCounter;
  const container = $("files");
  if (!project) return;
  try {
    const {branch,files} = await api("projects/" + project + "/changes");
    if (request !== gitCounter) return;
    $("branch").textContent = branch;
    $("count").textContent = files.length;
    $("worktree").disabled = false;
    const list = document.createDocumentFragment();
    for (const f of files) {
      const row = button("", "", () => showDiff(f.path));
      const status = el("b", "", f.status === "??" ? "U" : f.status);
      status.dataset.code = f.status;
      row.title = f.path;
      row.append(icon("diff"), el("span", "", f.path), status);
      list.append(row);
    }
    if (!files.length) {
      const clean = el("div", "clean", "工作区没有变更");
      clean.prepend(icon("check"));
      list.append(clean);
    }
    container.replaceChildren(list);
  } catch (err) {
    if (request !== gitCounter) return;
    $("count").textContent = 0;
    $("branch").textContent = "Git 不可用";
    $("worktree").disabled = true;
    container.replaceChildren(el("div", "clean", err.message.includes("not a git repository") ? "此目录不是 Git 仓库" : err.message));
  }
}

const attempts = new Map();
async function submit() {
  if ($("submit").disabled || sending) return;
  const text = $("prompt").value.trim();
  if (!text) return;
  const pid = project, source = draftId();
  const launch = session ? null : {project:pid, adapter:agent, model:state.adapters.find(a => a.id === agent)?.model_selection ? model : null};
  const signature = JSON.stringify([launch,text]);
  let attempt = attempts.get(source);
  if (attempt?.signature !== signature) {
    attempt = {signature, sid:session, session_id:session || crypto.randomUUID(), request_id:crypto.randomUUID()};
    attempts.set(source, attempt);
  }
  sending = true;
  composer();
  try {
    if (!attempt.sid) attempt.sid = (await api("sessions", {...launch,session_id:attempt.session_id})).id;
    const {sid, request_id} = attempt;
    await api("sessions/" + sid + "/prompt", {text,request_id});
    attempts.delete(source);
    if (source === draftId()) {
      if ($("prompt").value.trim() === text) $("prompt").value = "";
      session = sid;
      lastHistory = "";
      sync();
    }
    drafts.delete(source);
  } finally {
    sending = false;
    composer();
  }
}

$("prompt").oninput = composer;
$("prompt").onkeydown = e => {
  if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {
    e.preventDefault();
    submit().catch(report);
  }
};
$("submit").onclick = () => submit().catch(report);
$("agent").onchange = e => {agent = e.target.value; composer();};
$("filter").oninput = sidebar;
$("new").onclick = () => { $("filter").value = ""; select(project); };
$("refresh").onclick = refreshGit;
window.addEventListener("focus", refreshGit);
$("dismiss").onclick = () => $("modal").close();
$("open-first").onclick = $("add").onclick = () => ask("打开项目", "输入本机已有项目的绝对路径。", "/path/to/project", "", "打开", async path => {
  select((await api("projects", {path})).id);
});
$("worktree").onclick = () => ask("新建工作树", "从当前 HEAD 创建独立目录和新分支，不包含未提交的改动。", "feature/my-task", "", "创建", async branch => {
  select((await api("projects/" + project + "/worktrees", {branch})).id);
});
$("model").onclick = () => ask("选择模型", "填写 Agent 支持的模型 ID，留空使用默认配置。", "默认模型", model, "确定", value => {
  model = value;
  composer();
});
$("archive-button").onclick = () => control({action:"archive",archived:true}).then(() => select(project)).catch(report);
$("archives").onclick = () => {
  const body = modal("已归档会话");
  const archived = state.sessions.filter(s => s.archived);
  if (!archived.length) body.append(el("p", "", "暂无已归档的会话"));
  for (const s of archived) {
    const row = button("", "archive-row", async () => {
      await control({action:"archive",archived:false}, s.id);
      $("modal").close();
      select(s.project,s.id);
    });
    row.append(el("span", "", s.title), el("small", "", "恢复"));
    body.append(row);
  }
};
for (const preset of document.querySelectorAll("[data-task]")) preset.onclick = () => {
  $("prompt").value = preset.dataset.task;
  $("prompt").focus();
  composer();
};
window.onkeydown = e => {
  if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "n" && !$("modal").open) {
    e.preventDefault();
    $("new").click();
  }
};
sync();
