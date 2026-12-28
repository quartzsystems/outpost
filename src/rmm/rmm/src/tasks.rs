// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Tasks: what a technician writes, and every version of it.

use std::net::IpAddr;

use authz::{Action, Resource};
use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use http::{
    ApiError, ApiResult, ClientIp, CurrentSession, PlacedProblem, Problem,
    extract::{Json, Path},
};
use model::{OffsetDateTime, TaskContent, TaskId, TaskInput, TaskVersion};
use serde::{Deserialize, Serialize};
use task::{Document, Place, Shell, System};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{Rmm, devices::view_enum};

/// The largest request that saves a task: a document's own limit, and some
/// room around it.
pub const MAX_BODY_BYTES: usize = 5 << 20;
/// All scripts of a Script Editor task together: it has to reach a device.
const MAX_DOCUMENT_BYTES: usize = 4 << 20;

view_enum!(
    /// `editor` is one built in the Script Editor.
    TaskKindView from TaskKind { Bash, Batch, Powershell, Editor }
);

/// What a task does.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TaskContentView {
    /// Run with `bash`, or `/bin/sh` where there is none.
    Bash { script: String },
    /// Run with `cmd.exe`.
    Batch { script: String },
    /// Run with Windows PowerShell.
    Powershell { script: String },
    /// Built in the Script Editor.
    Editor { document: Document },
}

impl From<TaskContent> for TaskContentView {
    fn from(c: TaskContent) -> Self {
        match c {
            TaskContent::Script(Shell::Bash, script) => Self::Bash { script },
            TaskContent::Script(Shell::Batch, script) => Self::Batch { script },
            TaskContent::Script(Shell::Powershell, script) => Self::Powershell { script },
            TaskContent::Editor(document) => Self::Editor { document },
        }
    }
}

impl From<TaskContentView> for TaskContent {
    fn from(c: TaskContentView) -> Self {
        match c {
            TaskContentView::Bash { script } => Self::Script(Shell::Bash, script),
            TaskContentView::Batch { script } => Self::Script(Shell::Batch, script),
            TaskContentView::Powershell { script } => Self::Script(Shell::Powershell, script),
            TaskContentView::Editor { document } => Self::Editor(document),
        }
    }
}

/// A task as it should be.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SaveTask {
    pub name: String,
    pub description: String,
    /// The operating systems it is for.
    pub systems: Vec<System>,
    /// 1 second to 24 hours.
    pub timeout_seconds: u32,
    pub content: TaskContentView,
}

/// A task in the list: its latest version, without what it does.
#[derive(Debug, Serialize, ToSchema)]
pub struct TaskItem {
    pub id: Uuid,
    /// A shorter id for addresses, such as `/tasks/123456789`.
    pub short_id: i64,
    pub version: i32,
    pub name: String,
    pub description: String,
    pub kind: TaskKindView,
    pub systems: Vec<System>,
    pub timeout_seconds: u32,
    /// Who saved the latest version, and when.
    #[schema(required = true)]
    pub saved_by: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    pub saved_at: OffsetDateTime,
    /// On a device you may see.
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub last_run_at: Option<OffsetDateTime>,
    /// Scheduled tasks that use it: it cannot be deleted while there are any.
    pub scheduled: i64,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TaskList {
    pub items: Vec<TaskItem>,
}

/// A task in one of its versions.
#[derive(Debug, Serialize, ToSchema)]
pub struct TaskView {
    pub id: Uuid,
    pub short_id: i64,
    /// Of the version: what runs name.
    pub version_id: Uuid,
    pub version: i32,
    pub name: String,
    pub description: String,
    pub systems: Vec<System>,
    pub timeout_seconds: u32,
    pub content: TaskContentView,
    #[schema(required = true)]
    pub saved_by: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    pub saved_at: OffsetDateTime,
    /// The number of the version it was restored from.
    #[schema(required = true)]
    pub restored_from: Option<i32>,
}

impl From<TaskVersion> for TaskView {
    fn from(v: TaskVersion) -> Self {
        Self {
            id: v.task_id.as_uuid(),
            short_id: v.task_short_id,
            version_id: v.id.as_uuid(),
            version: v.number,
            name: v.input.name,
            description: v.input.description,
            systems: v.input.systems,
            timeout_seconds: v.input.timeout,
            content: v.input.content.into(),
            saved_by: v.saved_by,
            saved_at: v.saved_at,
            restored_from: v.restored_from,
        }
    }
}

/// One version of a task, without what it does.
#[derive(Debug, Serialize, ToSchema)]
pub struct TaskVersionItem {
    pub id: Uuid,
    pub version: i32,
    pub name: String,
    #[schema(required = true)]
    pub saved_by: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    pub saved_at: OffsetDateTime,
    #[schema(required = true)]
    pub restored_from: Option<i32>,
}

/// The latest first.
#[derive(Debug, Serialize, ToSchema)]
pub struct TaskVersionList {
    pub items: Vec<TaskVersionItem>,
}

pub(crate) fn no_such_task() -> ApiError {
    ApiError::not_found("No such task.")
}

pub(crate) fn missing(e: db::Error) -> ApiError {
    match e {
        db::Error::NotFound => no_such_task(),
        other => other.into(),
    }
}

/// Reads a task's id from the path: its id or its short id.
async fn resolve(conn: &mut db::PgConnection, id: &str) -> ApiResult<TaskId> {
    if let Ok(uuid) = id.parse::<Uuid>() {
        return Ok(TaskId::from_uuid(uuid));
    }
    let short_id = id.parse::<i64>().map_err(|_| no_such_task())?;
    db::tasks::id_for_short_id(conn, short_id)
        .await
        .map_err(missing)
}

impl SaveTask {
    fn validate(self) -> ApiResult<TaskInput> {
        let input = TaskInput::new(
            &self.name,
            &self.description,
            &self.systems,
            self.timeout_seconds,
            self.content.into(),
        )?;
        if let TaskContent::Editor(document) = &input.content {
            let problems: Vec<PlacedProblem> = document
                .problems()
                .into_iter()
                .map(|p| {
                    let (row, parameter) = match p.place {
                        Place::Task => (None, None),
                        Place::Parameter(i) => (None, u32::try_from(i).ok()),
                        Place::Row(id) => (Some(id), None),
                    };
                    PlacedProblem {
                        row,
                        parameter,
                        detail: p.message,
                    }
                })
                .collect();
            if !problems.is_empty() {
                return Err(ApiError::validation("The task would not run as it is.")
                    .with_problems(problems));
            }
            let size = serde_json::to_vec(document).map_or(usize::MAX, |d| d.len());
            if size > MAX_DOCUMENT_BYTES {
                return Err(ApiError::validation(
                    "All rows together must be at most 4 MB.",
                ));
            }
            // PostgreSQL's JSON has no place for it.
            if has_nul(document) {
                return Err(ApiError::validation("A row has a character that is none."));
            }
        }
        Ok(input)
    }
}

fn has_nul(document: &Document) -> bool {
    serde_json::to_string(document).is_ok_and(|d| d.contains("\\u0000"))
}

fn entry<'a>(
    current: &CurrentSession,
    ip: Option<IpAddr>,
    action: &'a str,
    v: &TaskVersion,
    more: serde_json::Value,
) -> db::audit::Entry<'a> {
    let mut detail = serde_json::json!({
        "name": v.input.name,
        "version": v.number,
        "version_id": v.id,
    });
    if let (Some(detail), serde_json::Value::Object(more)) = (detail.as_object_mut(), more) {
        detail.extend(more);
    }
    db::audit::Entry {
        actor_id: Some(current.user().id),
        company_id: None,
        action,
        resource_type: "task",
        resource_id: Some(v.task_id.as_uuid()),
        ip,
        detail,
    }
}

/// List the instance's tasks by name.
#[utoipa::path(
    get,
    path = "/rmm/tasks",
    tag = "rmm",
    operation_id = "listTasks",
    security(("session" = [])),
    responses(
        (status = OK, description = "The tasks", body = TaskList),
        (status = UNAUTHORIZED, description = "No valid session",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn list(
    State(rmm): State<Rmm>,
    current: CurrentSession,
) -> ApiResult<axum::Json<TaskList>> {
    current.authorize(Action::TaskList, Resource::Instance)?;
    let only = current.companies();
    let tasks = db::tasks::list(&rmm.pool, only.as_deref()).await?;
    Ok(axum::Json(TaskList {
        items: tasks
            .into_iter()
            .map(|t| TaskItem {
                id: t.id.as_uuid(),
                short_id: t.short_id,
                version: t.version,
                name: t.name,
                description: t.description,
                kind: t.kind.into(),
                systems: t.systems,
                timeout_seconds: t.timeout,
                saved_by: t.saved_by,
                saved_at: t.saved_at,
                last_run_at: t.last_run_at,
                scheduled: t.scheduled,
            })
            .collect(),
    }))
}

/// Get a task as it is now, by id or short id.
#[utoipa::path(
    get,
    path = "/rmm/tasks/{id}",
    tag = "rmm",
    operation_id = "getTask",
    params(("id" = String, Path, description = "Task id or short id")),
    security(("session" = [])),
    responses(
        (status = OK, description = "The task", body = TaskView),
        (status = NOT_FOUND, description = "No such task, or it was deleted",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn get(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<axum::Json<TaskView>> {
    current.authorize(Action::TaskList, Resource::Instance)?;
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let id = resolve(&mut conn, &id).await?;
    let task = db::tasks::latest(&mut *conn, id).await.map_err(missing)?;
    Ok(axum::Json(task.into()))
}

/// Create a task.
#[utoipa::path(
    post,
    path = "/rmm/tasks",
    tag = "rmm",
    operation_id = "createTask",
    request_body = SaveTask,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = CREATED, description = "The new task", body = TaskView),
        (status = FORBIDDEN, description = "Needs scripts.manage and access to all companies",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY,
            description = "Invalid input; for a Script Editor task `problems` says where",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn create(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Json(body): Json<SaveTask>,
) -> ApiResult<Response> {
    current.authorize(Action::TaskManage, Resource::Instance)?;
    let input = body.validate()?;
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let task = db::tasks::create(&mut tx, &input, current.user().id).await?;
    let audit = entry(&current, ip, "task.create", &task, serde_json::json!({}));
    db::audit::record(&mut *tx, &audit).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    Ok((StatusCode::CREATED, axum::Json(TaskView::from(task))).into_response())
}

/// Save a task as a new version. Its kind stays.
#[utoipa::path(
    put,
    path = "/rmm/tasks/{id}",
    tag = "rmm",
    operation_id = "updateTask",
    params(("id" = String, Path, description = "Task id or short id")),
    request_body = SaveTask,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "The task as saved", body = TaskView),
        (status = FORBIDDEN, description = "Needs scripts.manage and access to all companies",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such task",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY,
            description = "Invalid input; for a Script Editor task `problems` says where",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn update(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<String>,
    Json(body): Json<SaveTask>,
) -> ApiResult<axum::Json<TaskView>> {
    current.authorize(Action::TaskManage, Resource::Instance)?;
    let input = body.validate()?;
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let id = resolve(&mut tx, &id).await?;
    let before = db::tasks::latest_for_update(&mut tx, id)
        .await
        .map_err(missing)?;
    if before.input.content.kind() != input.content.kind() {
        return Err(ApiError::validation("A task's kind cannot be changed."));
    }
    if before.input == input {
        return Ok(axum::Json(before.into()));
    }
    let saved = db::tasks::save(&mut tx, &before, &input, current.user().id, None).await?;
    let audit = entry(&current, ip, "task.update", &saved, serde_json::json!({}));
    db::audit::record(&mut *tx, &audit).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(axum::Json(saved.into()))
}

/// Make a copy of a task as it is now.
#[utoipa::path(
    post,
    path = "/rmm/tasks/{id}/duplicate",
    tag = "rmm",
    operation_id = "duplicateTask",
    params(("id" = String, Path, description = "Task id or short id")),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = CREATED, description = "The copy", body = TaskView),
        (status = FORBIDDEN, description = "Needs scripts.manage and access to all companies",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such task",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn duplicate(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    current.authorize(Action::TaskManage, Resource::Instance)?;
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let id = resolve(&mut tx, &id).await?;
    let from = db::tasks::latest(&mut *tx, id).await.map_err(missing)?;
    let mut input = from.input;
    let room = model::MAX_TASK_NAME_CHARS - " (copy)".len();
    input.name = format!(
        "{} (copy)",
        input.name.chars().take(room).collect::<String>()
    );
    let copy = db::tasks::create(&mut tx, &input, current.user().id).await?;
    let more = serde_json::json!({ "copy_of": from.task_id });
    db::audit::record(&mut *tx, &entry(&current, ip, "task.create", &copy, more)).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    Ok((StatusCode::CREATED, axum::Json(TaskView::from(copy))).into_response())
}

/// Delete a task that no scheduled task uses. What it ran, and in which
/// versions, stays.
#[utoipa::path(
    delete,
    path = "/rmm/tasks/{id}",
    tag = "rmm",
    operation_id = "deleteTask",
    params(("id" = String, Path, description = "Task id or short id")),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = NO_CONTENT, description = "Deleted"),
        (status = FORBIDDEN, description = "Needs scripts.manage and access to all companies",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such task",
            body = Problem, content_type = "application/problem+json"),
        (status = CONFLICT, description = "A scheduled task uses it (`task_in_use`)",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn delete(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    current.authorize(Action::TaskManage, Resource::Instance)?;
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let id = resolve(&mut tx, &id).await?;
    let task = db::tasks::latest_for_update(&mut tx, id)
        .await
        .map_err(missing)?;
    let scheduled = db::tasks::scheduled(&mut *tx, id).await?;
    if !scheduled.is_empty() {
        return Err(ApiError::conflict(
            "task_in_use",
            format!("Scheduled tasks use it: {}.", scheduled.join(", ")),
        ));
    }
    db::tasks::archive(&mut *tx, id).await.map_err(missing)?;
    let audit = entry(&current, ip, "task.delete", &task, serde_json::json!({}));
    db::audit::record(&mut *tx, &audit).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(StatusCode::NO_CONTENT)
}

/// List a task's versions, also of a deleted one.
#[utoipa::path(
    get,
    path = "/rmm/tasks/{id}/versions",
    tag = "rmm",
    operation_id = "listTaskVersions",
    params(("id" = String, Path, description = "Task id or short id")),
    security(("session" = [])),
    responses(
        (status = OK, description = "The versions", body = TaskVersionList),
        (status = NOT_FOUND, description = "No such task",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn versions(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<axum::Json<TaskVersionList>> {
    current.authorize(Action::TaskList, Resource::Instance)?;
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let id = resolve(&mut conn, &id).await?;
    let versions = db::tasks::versions(&mut *conn, id).await?;
    if versions.is_empty() {
        return Err(no_such_task());
    }
    Ok(axum::Json(TaskVersionList {
        items: versions
            .into_iter()
            .map(|v| TaskVersionItem {
                id: v.id.as_uuid(),
                version: v.number,
                name: v.name,
                saved_by: v.saved_by,
                saved_at: v.saved_at,
                restored_from: v.restored_from,
            })
            .collect(),
    }))
}

/// Get one version of a task, also of a deleted one.
#[utoipa::path(
    get,
    path = "/rmm/tasks/{id}/versions/{version}",
    tag = "rmm",
    operation_id = "getTaskVersion",
    params(
        ("id" = String, Path, description = "Task id or short id"),
        ("version" = i32, Path, description = "The version's number"),
    ),
    security(("session" = [])),
    responses(
        (status = OK, description = "The version", body = TaskView),
        (status = NOT_FOUND, description = "No such task or version",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn version(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Path((id, number)): Path<(String, i32)>,
) -> ApiResult<axum::Json<TaskView>> {
    current.authorize(Action::TaskList, Resource::Instance)?;
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let id = resolve(&mut conn, &id).await?;
    let version = db::tasks::version(&mut *conn, id, number)
        .await
        .map_err(missing)?;
    Ok(axum::Json(version.into()))
}

/// Save an earlier version again, as the latest.
#[utoipa::path(
    post,
    path = "/rmm/tasks/{id}/versions/{version}/restore",
    tag = "rmm",
    operation_id = "restoreTaskVersion",
    params(
        ("id" = String, Path, description = "Task id or short id"),
        ("version" = i32, Path, description = "The version's number"),
    ),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "The task as it is now", body = TaskView),
        (status = FORBIDDEN, description = "Needs scripts.manage and access to all companies",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such task or version",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn restore(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path((id, number)): Path<(String, i32)>,
) -> ApiResult<axum::Json<TaskView>> {
    current.authorize(Action::TaskManage, Resource::Instance)?;
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let id = resolve(&mut tx, &id).await?;
    let before = db::tasks::latest_for_update(&mut tx, id)
        .await
        .map_err(missing)?;
    if before.number == number {
        return Ok(axum::Json(before.into()));
    }
    let old = db::tasks::version(&mut *tx, id, number)
        .await
        .map_err(missing)?;
    let user = current.user().id;
    let saved = db::tasks::save(&mut tx, &before, &old.input, user, Some(number)).await?;
    let more = serde_json::json!({ "restored_from": number });
    db::audit::record(&mut *tx, &entry(&current, ip, "task.update", &saved, more)).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(axum::Json(saved.into()))
}
