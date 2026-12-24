use std::{path::PathBuf, sync::Arc};

use agent_adapter::Control;
use axum::{
    Json, Router,
    extract::{Path, Query, Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{git, workbench::Workbench};

#[derive(Clone)]
pub struct App {
    pub host: Arc<Workbench>,
    pub data: PathBuf,
    pub token: String,
    pub address: String,
    pub project: String,
}

struct ApiError(anyhow::Error);
impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        Self(e)
    }
}
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":format!("{:#}",self.0)})),
        )
            .into_response()
    }
}
type Reply = Result<Json<Value>, ApiError>;

async fn guard(State(app): State<App>, request: Request, next: Next) -> Response {
    let h = request.headers();
    if h.get(header::HOST).and_then(|v| v.to_str().ok()) != Some(&app.address)
        || h.get(header::ORIGIN)
            .is_some_and(|v| v != &format!("http://{}", app.address))
        || (request.uri().path().starts_with("/api/")
            && h.get("x-agent-one").and_then(|v| v.to_str().ok()) != Some(&app.token))
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut res = next.run(request).await;
    res.headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    res.headers_mut().insert(header::CONTENT_SECURITY_POLICY,
        "default-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'".parse().unwrap());
    res.headers_mut()
        .insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    res
}

pub fn router(app: App) -> Router {
    Router::new()
        .route("/", get(async || Html(include_str!("../ui/index.html"))))
        .route(
            "/app.js",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../ui/app.js"),
                )
            }),
        )
        .route(
            "/style.css",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../ui/style.css"),
                )
            }),
        )
        .route(
            "/icon.svg",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "image/svg+xml")],
                    include_str!("../ui/icon.svg"),
                )
            }),
        )
        .route("/api/state", get(snapshot))
        .route("/api/teams", post(runs::team))
        .route("/api/runs/{id}/worktree", post(runs::worktree))
        .route("/api/runs/{id}/preview", post(runs::preview))
        .route("/api/runs/{id}/apply", post(runs::apply))
        .route("/api/runs/{id}/undo", post(runs::undo))
        .route("/api/runs", get(runs::recent).post(runs::launch))
        .route("/api/runs/{id}", get(runs::report))
        .route("/api/runs/{id}/wait", get(runs::wait))
        .route("/api/runs/{id}/control", post(runs::control))
        .route("/api/projects", post(project))
        .route("/api/projects/{id}/changes", get(changes))
        .route("/api/projects/{id}/diff", get(diff))
        .route("/api/projects/{id}/worktrees", post(worktree))
        .route("/api/sessions", post(create))
        .route("/api/sessions/{id}/prompt", post(prompt))
        .route("/api/sessions/{id}/control", post(control))
        .route("/api/sessions/{id}/requests/{key}", get(task))
        .route("/api/sessions/{id}/requests/{key}/wait", get(wait))
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app)
}

#[derive(Deserialize)]
struct Snapshot {
    session: Option<String>,
    since: Option<u64>,
}

async fn snapshot(State(app): State<App>, Query(q): Query<Snapshot>) -> Reply {
    let mut state = app.host.snapshot(q.session.as_deref(), q.since).await?;
    if !state.is_null() {
        state["initial_project"] = json!(app.project);
    }
    Ok(Json(state))
}

#[derive(Deserialize)]
struct Project {
    path: PathBuf,
}
async fn project(State(app): State<App>, Json(p): Json<Project>) -> Reply {
    if !p.path.is_absolute() {
        return Err(ApiError(anyhow::anyhow!("请输入绝对路径")));
    }
    Ok(Json(json!({"id":app.host.add_project(&p.path)?})))
}

#[derive(Deserialize)]
struct Worktree {
    branch: String,
}
async fn worktree(
    State(app): State<App>,
    Path(pid): Path<String>,
    Json(p): Json<Worktree>,
) -> Reply {
    let root = app.host.project_path(&pid)?;
    let (id, path) = app
        .host
        .create_worktree(&root, &app.data, &p.branch)
        .await?;
    Ok(Json(json!({"id":id,"path":path})))
}

async fn changes(
    State(app): State<App>,
    Path(pid): Path<String>,
) -> Result<Json<git::Changes>, ApiError> {
    Ok(Json(git::changes(&app.host.project_path(&pid)?).await?))
}

#[derive(Deserialize)]
struct Diff {
    path: String,
}
async fn diff(State(app): State<App>, Path(pid): Path<String>, Query(q): Query<Diff>) -> Reply {
    Ok(Json(
        json!({"diff":git::diff(&app.host.project_path(&pid)?,&q.path).await?}),
    ))
}

#[derive(Deserialize)]
struct Create {
    session_id: Option<String>,
    project: String,
    adapter: String,
    model: Option<String>,
}
async fn create(State(app): State<App>, Json(c): Json<Create>) -> Reply {
    let model = c.model.as_deref().map(str::trim).filter(|m| !m.is_empty());
    Ok(Json(
        json!({"id":app.host.launch(&c.project,&c.adapter,model,c.session_id)?}),
    ))
}

#[derive(Deserialize)]
struct Prompt {
    text: String,
    request_id: Option<String>,
}
async fn prompt(State(app): State<App>, Path(sid): Path<String>, Json(p): Json<Prompt>) -> Reply {
    let mut receipt = json!(app.host.send(sid, p.text, p.request_id)?);
    receipt["ok"] = json!(true);
    Ok(Json(receipt))
}

async fn task(State(app): State<App>, Path((sid, key)): Path<(String, String)>) -> Reply {
    Ok(Json(json!(app.host.task(&sid, &key)?)))
}
#[derive(Deserialize)]
struct Wait {
    timeout_ms: Option<u64>,
}
mod runs;
async fn wait(
    State(app): State<App>,
    Path((sid, key)): Path<(String, String)>,
    Query(q): Query<Wait>,
) -> Reply {
    let duration = std::time::Duration::from_millis(q.timeout_ms.unwrap_or(15_000));
    Ok(Json(json!(
        app.host.wait_request(&sid, &key, duration).await?
    )))
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum Action {
    Cancel {
        request_id: Option<String>,
    },
    Remove {
        request_id: String,
    },
    Resume {
        request_id: String,
    },
    Decide {
        request: String,
        allow: bool,
        request_id: Option<String>,
    },
    Archive {
        archived: bool,
    },
}
async fn control(
    State(app): State<App>,
    Path(sid): Path<String>,
    Json(action): Json<Action>,
) -> Reply {
    match action {
        Action::Cancel { request_id } => {
            app.host
                .control_request(&sid, request_id.as_deref(), Control::Cancel)?
        }
        Action::Remove { request_id } => app.host.remove_queued(&sid, &request_id)?,
        Action::Resume { request_id } => app.host.resume_queue(&sid, &request_id)?,
        Action::Decide {
            request,
            allow,
            request_id,
        } => app.host.control_request(
            &sid,
            request_id.as_deref(),
            Control::Decide { request, allow },
        )?,
        Action::Archive { archived } => app.host.archive(&sid, archived)?,
    }
    Ok(Json(json!({"ok":true})))
}
