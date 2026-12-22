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

use crate::{git, store::id, workbench::Workbench};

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
        .route("/api/projects", post(project))
        .route("/api/projects/{id}/changes", get(changes))
        .route("/api/projects/{id}/diff", get(diff))
        .route("/api/projects/{id}/worktrees", post(worktree))
        .route("/api/sessions", post(create))
        .route("/api/sessions/{id}/prompt", post(prompt))
        .route("/api/sessions/{id}/control", post(control))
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
    let folder = root.file_name().unwrap_or_default().to_string_lossy();
    let target = app
        .data
        .join("worktrees")
        .join(format!("{folder}-{}", &id()[..8]));
    git::worktree(&root, &target, p.branch.trim()).await?;
    Ok(Json(json!({"id":app.host.add_project(&target)?})))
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
    project: String,
    adapter: String,
    model: Option<String>,
}
async fn create(State(app): State<App>, Json(c): Json<Create>) -> Reply {
    let model = c.model.as_deref().map(str::trim).filter(|m| !m.is_empty());
    Ok(Json(
        json!({"id":app.host.create(&c.project,&c.adapter,model)?}),
    ))
}

#[derive(Deserialize)]
struct Prompt {
    text: String,
}
async fn prompt(State(app): State<App>, Path(sid): Path<String>, Json(p): Json<Prompt>) -> Reply {
    app.host.submit(sid, p.text)?;
    Ok(Json(json!({"ok":true})))
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum Action {
    Cancel,
    Decide { request: String, allow: bool },
    Archive { archived: bool },
}
async fn control(
    State(app): State<App>,
    Path(sid): Path<String>,
    Json(action): Json<Action>,
) -> Reply {
    match action {
        Action::Cancel => app.host.control(&sid, Control::Cancel)?,
        Action::Decide { request, allow } => {
            app.host.control(&sid, Control::Decide { request, allow })?
        }
        Action::Archive { archived } => app.host.archive(&sid, archived)?,
    }
    Ok(Json(json!({"ok":true})))
}
