// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The remote desktop component: everything about seeing and controlling a
//! device from the viewer.
//!
//! It will own remote sessions: starting them, bringing the viewer and the
//! remote agent together, relaying between them, and their history. Its tables
//! are prefixed `remote_`.
//!
//! It never depends on `rmm`, nor `rmm` on it: what both need lives in
//! `core/`, `security/` or `database/`. The `api` crate mounts [`router`]
//! behind its session middleware.

use std::sync::Arc;

use authz::{Action, Actor, Resource};
use axum::{Extension, Json, http::StatusCode};
use db::sessions::ActiveSession;
use serde::Serialize;
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};

/// The component's routes, for `api` to mount under `/api/v1`, behind the
/// middleware that puts the [`ActiveSession`] in the request. A refusal is a
/// bare status, which `api` turns into problem+json.
pub fn router<S: Clone + Send + Sync + 'static>() -> OpenApiRouter<S> {
    OpenApiRouter::new().routes(routes!(status))
}

/// Whether the remote desktop component is running.
#[derive(Debug, Serialize, ToSchema)]
pub struct RemoteStatus {
    /// Always `remote`.
    pub component: &'static str,
    /// Always `ok`: a component that is not running does not answer.
    pub status: &'static str,
}

/// The state of the remote desktop component.
#[utoipa::path(
    get,
    path = "/remote/status",
    tag = "remote",
    operation_id = "remoteStatus",
    security(("session" = [])),
    responses(
        (status = OK, description = "The component is running", body = RemoteStatus),
        (status = UNAUTHORIZED, description = "No valid session",
            body = ref("#/components/schemas/Problem"), content_type = "application/problem+json"),
        (status = FORBIDDEN, description = "The user may not use administration",
            body = ref("#/components/schemas/Problem"), content_type = "application/problem+json"),
    )
)]
async fn status(
    Extension(session): Extension<Arc<ActiveSession>>,
) -> Result<Json<RemoteStatus>, StatusCode> {
    let actor = Actor {
        user_id: session.user.id,
        role: session.user.role,
        access: &session.access,
    };
    authz::authorize(&actor, Action::AdminAccess, Resource::Instance)
        .map_err(|_| StatusCode::FORBIDDEN)?;
    Ok(Json(RemoteStatus {
        component: "remote",
        status: "ok",
    }))
}
