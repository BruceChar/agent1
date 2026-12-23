//! Server-initiated requests. The workbench supports single-use decisions only.
use crate::{Emit, rpc::Rpc};
use anyhow::Result;
use serde_json::{Value, json};

fn offered(params: &Value, choice: &str) -> bool {
    match params.get("availableDecisions") {
        None | Some(Value::Null) => true,
        Some(Value::Array(values)) => values.iter().any(|v| v == choice),
        _ => false,
    }
}

pub(super) async fn handle(rpc: &mut Rpc, msg: &Value, deny: bool, emit: Emit<'_>) -> Result<()> {
    let id = &msg["id"];
    let p = &msg["params"];
    let title = match msg["method"].as_str() {
        Some("item/commandExecution/requestApproval")
            if p["networkApprovalContext"].is_object() =>
        {
            "访问网络"
        }
        Some("item/commandExecution/requestApproval") => "执行命令",
        Some("item/fileChange/requestApproval") => "修改文件",
        Some("item/permissions/requestApproval") => {
            return rpc
                .reply(id, json!({"permissions":{}, "scope":"turn"}))
                .await;
        }
        Some("mcpServer/elicitation/request") => {
            return rpc
                .reply(id, json!({"action":"decline","content":null}))
                .await;
        }
        _ => return rpc.unsupported(msg).await,
    };
    let no = if offered(p, "decline") {
        json!({"decision":"decline"})
    } else {
        json!({"decision":"cancel"})
    };
    if deny {
        return rpc.reply(id, no).await;
    }
    let mut fields = Vec::new();
    let network = &p["networkApprovalContext"];
    if let Some(host) = network["host"].as_str() {
        fields.push(format!(
            "{} · {}",
            network["protocol"].as_str().unwrap_or("网络"),
            host
        ));
    }
    for key in ["command", "cwd", "grantRoot", "reason"] {
        if let Some(v) = p[key].as_str() {
            fields.push(v.to_owned());
        }
    }
    if fields.is_empty() {
        fields.push(format!(
            "请求项目 {}",
            p["itemId"].as_str().unwrap_or("未知")
        ));
    }
    let once = offered(p, "accept").then(|| json!({"decision":"accept"}));
    rpc.permission(id, title.into(), fields.join("\n"), once, no, emit)
}

#[cfg(test)]
mod tests {
    use super::offered;
    use serde_json::json;

    #[test]
    fn persistent_decisions_never_enable_once() {
        assert!(offered(&json!({}), "accept"));
        assert!(offered(
            &json!({"availableDecisions":["accept","decline"]}),
            "accept"
        ));
        for choices in [
            json!([]),
            json!("accept"),
            json!(["acceptForSession",{"acceptWithExecpolicyAmendment":{}}]),
        ] {
            assert!(!offered(&json!({"availableDecisions":choices}), "accept"));
        }
    }
}
