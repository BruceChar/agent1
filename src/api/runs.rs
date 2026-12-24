use super::*;
use crate::orchestration::{Action, Plan, Run, Summary};

type Report = Result<Json<Run>, ApiError>;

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
