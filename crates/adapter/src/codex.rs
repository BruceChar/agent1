use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::{
    Adapter, AgentSession, Control, Descriptor, Emit, Event, OpenSession, Outcome,
    rpc::{Incoming, Rpc, required},
};

pub struct Codex(pub PathBuf);

#[derive(Clone, Debug, Default)]
pub struct ModelCatalog {
    pub options: Vec<ModelOption>,
    /// Only carry identifiers and display names into the UI, never auth settings.
    pub providers: Vec<(String, String)>,
    pub default_provider: Option<String>,
    /// Set only for an explicit signed-out response from the default OpenAI provider.
    pub login_required: bool,
    pub configured_model: Option<String>,
    pub configured_effort: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct ModelOption {
    pub id: String,
    pub name: String,
    pub efforts: Vec<String>,
    pub default_effort: Option<String>,
    pub is_default: bool,
}

fn nonempty(v: &Value) -> Option<&str> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty())
}

impl ModelCatalog {
    fn add_page(&mut self, page: &Value) -> Result<()> {
        let Some(data) = page["data"].as_array() else {
            bail!("Codex 返回的模型列表无效");
        };
        for item in data {
            if item["hidden"] == true {
                continue;
            }
            let Some(id) = nonempty(&item["model"]).or_else(|| nonempty(&item["id"])) else {
                continue;
            };
            if self.options.iter().any(|m| m.id == id) {
                continue;
            }
            let mut efforts = vec![];
            for e in item["supportedReasoningEfforts"]
                .as_array()
                .into_iter()
                .flatten()
            {
                if let Some(value) = nonempty(&e["reasoningEffort"]).or_else(|| nonempty(e))
                    && !efforts.iter().any(|v| v == value)
                {
                    efforts.push(value.to_string());
                }
            }
            let default_effort = nonempty(&item["defaultReasoningEffort"])
                .filter(|e| efforts.iter().any(|v| v == e))
                .map(str::to_owned);
            self.options.push(ModelOption {
                id: id.into(),
                name: nonempty(&item["displayName"]).unwrap_or(id).into(),
                efforts,
                default_effort,
                is_default: item["isDefault"] == true,
            });
        }
        Ok(())
    }
    pub fn default_model(&self) -> Option<&str> {
        self.configured_model.as_deref().or_else(|| {
            self.options
                .iter()
                .find(|m| m.is_default)
                .map(|m| m.id.as_str())
        })
    }
    pub fn find(&self, id: &str) -> Option<&ModelOption> {
        let id = if id.is_empty() {
            self.default_model()?
        } else {
            id
        };
        self.options.iter().find(|m| m.id == id)
    }
}

impl Codex {
    async fn connect(&self, cwd: &Path) -> Result<Rpc> {
        let mut rpc = Rpc::spawn(
            &self.0,
            &["app-server".into(), "--stdio".into()],
            cwd,
            false,
        )?;
        rpc.call("initialize", json!({"clientInfo":{"name":"agent_one","title":"Agent One","version":env!("CARGO_PKG_VERSION")}})).await?;
        rpc.notify("initialized", json!({})).await?;
        Ok(rpc)
    }
}

#[async_trait]
impl Adapter for Codex {
    fn descriptor(&self) -> Descriptor {
        Descriptor {
            id: "codex",
            name: "Codex",
            model_selection: true,
            access: "工作区写入 · 按需审批",
        }
    }

    async fn open(&self, options: OpenSession) -> Result<Box<dyn AgentSession>> {
        self.open_configured(options, false).await
    }

    async fn models(&self, cwd: &Path, provider: Option<&str>) -> Result<ModelCatalog> {
        let mut rpc = self.connect(cwd).await?;
        let mut models = ModelCatalog::default();
        let mut req = json!({"limit":100,"includeHidden":false});
        if let Some(id) = provider {
            req["modelProvider"] = json!(id);
        }
        let mut cursors = std::collections::HashSet::new();
        loop {
            let page = rpc.call("model/list", req.clone()).await?;
            models.add_page(&page)?;
            let Some(next) = nonempty(&page["nextCursor"]) else {
                break;
            };
            anyhow::ensure!(
                cursors.insert(next.to_string()) && cursors.len() < 50,
                "模型列表分页异常"
            );
            req["cursor"] = json!(next);
        }
        // Older servers may lack config/read. A valid catalog is still usable.
        if let Ok(config) = rpc
            .call("config/read", json!({"includeLayers":false,"cwd":cwd}))
            .await
        {
            models.default_provider =
                nonempty(&config["config"]["model_provider"]).map(str::to_owned);
            models.configured_model = nonempty(&config["config"]["model"]).map(str::to_owned);
            models.configured_effort =
                nonempty(&config["config"]["model_reasoning_effort"]).map(str::to_owned);
        }
        if let Ok(response) = rpc.call("modelProvider/list", json!({})).await {
            if let Some(default) = nonempty(&response["defaultProviderId"]) {
                models.default_provider = Some(default.into());
            }
            for entry in response["data"].as_array().into_iter().flatten() {
                if let Some(id) = nonempty(&entry["id"])
                    && !models.providers.iter().any(|(v, _)| v == id)
                {
                    models
                        .providers
                        .push((id.into(), nonempty(&entry["name"]).unwrap_or(id).to_owned()));
                }
            }
        }
        if provider.is_some() && provider != models.default_provider.as_deref() {
            models.configured_model = None;
            models.configured_effort = None;
        } else if models.default_provider.as_deref() == Some("openai") {
            // The account response may contain personal data. Keep only this
            // bit, never refresh credentials, and tolerate older app-servers.
            if let Ok(Ok(status)) = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                rpc.call("account/read", json!({"refreshToken":false})),
            )
            .await
            {
                models.login_required = status["requiresOpenaiAuth"] == true
                    && status.get("account").is_some_and(Value::is_null);
            }
        }
        Ok(models)
    }

    async fn open_configured(
        &self,
        options: OpenSession,
        read_only: bool,
    ) -> Result<Box<dyn AgentSession>> {
        let mut rpc = self.connect(&options.cwd).await?;
        let mut params = if read_only {
            json!({"cwd":options.cwd,"approvalPolicy":"never","sandbox":"read-only"})
        } else {
            json!({"cwd":options.cwd,"approvalPolicy":"on-request","sandbox":"workspace-write"})
        };
        if let Some(provider) = options.provider {
            params["modelProvider"] = json!(provider);
        }
        if let Some(model) = options.model {
            params["model"] = json!(model);
        }
        let method = if let Some(thread) = options.resume {
            params["threadId"] = json!(thread);
            params["excludeTurns"] = json!(true);
            "thread/resume"
        } else {
            "thread/start"
        };
        let r = rpc.call(method, params).await?;
        let thread = required(&r["thread"]["id"])?.to_owned();
        Ok(Box::new(Session {
            rpc,
            thread,
            read_only,
            model: None,
            effort: None,
        }))
    }
}

struct Session {
    model: Option<String>,
    effort: Option<String>,
    read_only: bool,
    rpc: Rpc,
    thread: String,
}

#[async_trait]
impl AgentSession for Session {
    fn remote_id(&self) -> &str {
        &self.thread
    }

    fn set_inference(&mut self, model: Option<String>, effort: Option<String>) -> Result<()> {
        self.model = model;
        self.effort = effort;
        Ok(())
    }

    async fn prompt(
        &mut self,
        text: String,
        controls: &mut mpsc::Receiver<Control>,
        emit: Emit<'_>,
    ) -> Result<Outcome> {
        self.prompt_with_images(text, Vec::new(), controls, emit)
            .await
    }

    async fn prompt_with_images(
        &mut self,
        text: String,
        images: Vec<PathBuf>,
        controls: &mut mpsc::Receiver<Control>,
        emit: Emit<'_>,
    ) -> Result<Outcome> {
        let rpc = &mut self.rpc;
        let mut input = vec![json!({"type":"text","text":text})];
        for path in images {
            anyhow::ensure!(path.is_absolute() && path.is_file(), "图片已失效");
            input.push(json!({"type":"localImage","path":path}));
        }
        let mut params = json!({"threadId":self.thread,"input":input});
        if let Some(model) = &self.model {
            params["model"] = json!(model);
        }
        if let Some(effort) = &self.effort {
            params["effort"] = json!(effort);
        }
        let start = rpc.request("turn/start", params).await?;
        let mut turn = None;
        let mut interrupt = false;
        loop {
            if interrupt && let Some(id) = &turn {
                rpc.request(
                    "turn/interrupt",
                    json!({"threadId":self.thread,"turnId":id}),
                )
                .await?;
                interrupt = false;
            }
            let msg = match rpc.next(controls).await? {
                Incoming::Cancel => {
                    interrupt = true;
                    continue;
                }
                Incoming::Message(msg) => msg,
            };
            let Some(method) = msg["method"].as_str() else {
                if msg["id"] == start {
                    turn = Some(required(&msg["result"]["turn"]["id"])?.to_owned());
                }
                continue;
            };
            let p = &msg["params"];
            if p.get("threadId").is_some_and(|id| id != &self.thread)
                || turn
                    .as_ref()
                    .is_some_and(|id| p.get("turnId").is_some_and(|t| t != id))
            {
                rpc.unsupported(&msg).await?;
                continue;
            }
            match method {
                "turn/started" => turn = Some(required(&p["turn"]["id"])?.to_owned()),
                "item/agentMessage/delta" => emit(Event::Text {
                    item: required(&p["itemId"])?.to_owned(),
                    text: p["delta"].as_str().unwrap_or_default().to_owned(),
                    replace: false,
                })?,
                "item/started" | "item/completed" => {
                    render_item(&p["item"], method == "item/completed", emit)?
                }
                "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
                    if self.read_only {
                        rpc.reply(&msg["id"], json!({"decision":"decline"})).await?;
                        continue;
                    }
                    let title = if method.contains("commandExecution") {
                        "执行命令"
                    } else {
                        "修改文件"
                    };
                    let mut detail = ["command", "cwd", "grantRoot", "reason"]
                        .iter()
                        .filter_map(|k| p[k].as_str())
                        .collect::<Vec<_>>()
                        .join("\n");
                    if let Some(network) = p.get("networkApprovalContext").filter(|v| !v.is_null())
                    {
                        detail.push_str(&format!("\n{}", serde_json::to_string_pretty(network)?));
                    }
                    if detail.is_empty() {
                        detail = serde_json::to_string_pretty(p)?;
                    }
                    rpc.permission(
                        &msg["id"],
                        title.into(),
                        detail,
                        Some(json!({"decision":"accept"})),
                        json!({"decision":"decline"}),
                        emit,
                    )?;
                }
                "item/permissions/requestApproval" => {
                    rpc.reply(&msg["id"], json!({"permissions":{}})).await?
                }
                "turn/completed" => {
                    let t = &p["turn"];
                    if turn.as_ref().is_some_and(|id| t["id"] != *id) {
                        continue;
                    }
                    let cancelled = rpc.end_turn();
                    return match t["status"].as_str() {
                        Some("interrupted") => Ok(Outcome::Cancelled),
                        Some("completed") if cancelled => Ok(Outcome::Cancelled),
                        Some("completed") => Ok(Outcome::Completed),
                        _ => bail!(
                            "{}",
                            t["error"]["message"].as_str().unwrap_or("Codex 回合失败")
                        ),
                    };
                }
                _ => rpc.unsupported(&msg).await?,
            }
        }
    }
}

fn render_item(item: &Value, done: bool, emit: Emit<'_>) -> Result<()> {
    let id = required(&item["id"])?.to_owned();
    let (title, detail) = match item["type"].as_str() {
        Some("agentMessage") if done => {
            return emit(Event::Text {
                item: id,
                text: item["text"].as_str().unwrap_or_default().into(),
                replace: true,
            });
        }
        Some("commandExecution") => (
            item["command"].as_str().unwrap_or("执行命令").to_owned(),
            item["aggregatedOutput"].as_str().unwrap_or_default().into(),
        ),
        Some("fileChange") => (
            "修改文件".into(),
            item["changes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|c| c["path"].as_str())
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        Some("mcpToolCall") => (
            format!("{} / {}", item["server"], item["tool"]),
            item["arguments"].to_string(),
        ),
        Some("plan") => (
            "执行计划".into(),
            item["text"].as_str().unwrap_or_default().into(),
        ),
        _ => return Ok(()),
    };
    let status = item["status"]
        .as_str()
        .unwrap_or(if done { "completed" } else { "running" })
        .to_owned();
    emit(Event::Activity {
        item: id,
        title,
        detail,
        status,
    })
}
