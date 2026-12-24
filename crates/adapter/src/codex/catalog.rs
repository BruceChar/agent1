use crate::app_server::Client;
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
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

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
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

pub(super) async fn load(
    mut client: Client,
    cwd: &Path,
    provider: Option<&str>,
) -> Result<ModelCatalog> {
    let mut models = ModelCatalog::default();
    let mut cursor = None;
    let mut cursors = std::collections::HashSet::new();
    loop {
        let page = client.models(provider, cursor.as_deref()).await?;
        models.add_page(&page)?;
        let Some(next) = nonempty(&page["nextCursor"]) else {
            break;
        };
        anyhow::ensure!(
            cursors.insert(next.to_string()) && cursors.len() < 50,
            "模型列表分页异常"
        );
        cursor = Some(next.to_owned());
    }
    // Older servers may lack config/read. A valid catalog is still usable.
    if let Ok(config) = client.config(cwd).await {
        models.default_provider = nonempty(&config["config"]["model_provider"]).map(str::to_owned);
        models.configured_model = nonempty(&config["config"]["model"]).map(str::to_owned);
        models.configured_effort =
            nonempty(&config["config"]["model_reasoning_effort"]).map(str::to_owned);
    }
    if let Ok(response) = client.providers().await {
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
        models.login_required = client.login_required().await;
    }
    Ok(models)
}
