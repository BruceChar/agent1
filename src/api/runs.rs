use super::*;
use crate::orchestration::{Action, Plan, Run, Summary};

type Report = Result<Json<Run>, ApiError>;

pub(super) async fn team(State(app): State<App>, Json(goal): Json<crate::team::Goal>) -> Report {
    Ok(Json(app.host.launch_team(goal)?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Grant {
    attempt: String,
}

pub(super) async fn worktree(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(grant): Json<Grant>,
) -> Report {
    Ok(Json(
        app.host
            .allow_worktree(&id, &grant.attempt, &app.data)
            .await?,
    ))
}

pub(super) async fn launch(State(app): State<App>, Json(plan): Json<Plan>) -> Report {
    Ok(Json(app.host.launch_run(plan)?))
}

pub(super) async fn report(State(app): State<App>, Path(id): Path<String>) -> Report {
    Ok(Json(app.host.run_report(&id)?))
}

#[derive(Deserialize)]
pub(super) struct Project {
    project: String,
}

pub(super) async fn recent(
    State(app): State<App>,
    Query(q): Query<Project>,
) -> Result<Json<Vec<Summary>>, ApiError> {
    Ok(Json(app.host.recent_runs(&q.project)?))
}

pub(super) async fn control(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(action): Json<Action>,
) -> Report {
    Ok(Json(app.host.control_run(&id, action)?))
}

pub(super) async fn wait(
    State(app): State<App>,
    Path(id): Path<String>,
    Query(q): Query<Wait>,
) -> Report {
    let duration = std::time::Duration::from_millis(q.timeout_ms.unwrap_or(15_000));
    Ok(Json(app.host.wait_run(&id, duration).await?))
}

use crate::git::review::{Preview, Receipt, Selection};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Filter {
    include: Option<Vec<Selection>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Confirm {
    preview: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Undo {
    receipt: String,
}

pub(super) async fn preview(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(filter): Json<Filter>,
) -> Result<Json<Preview>, ApiError> {
    Ok(Json(app.host.preview_team(&id, filter.include).await?))
}
pub(super) async fn apply(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(action): Json<Confirm>,
) -> Result<Json<Receipt>, ApiError> {
    Ok(Json(app.host.apply_team(&id, &action.preview).await?))
}
pub(super) async fn undo(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(action): Json<Undo>,
) -> Result<Json<()>, ApiError> {
    app.host.undo_team(&id, &action.receipt).await?;
    Ok(Json(()))
}
