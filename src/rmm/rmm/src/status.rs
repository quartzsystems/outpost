// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

use authz::{Action, Resource};
use axum::Json;
use http::{ApiResult, CurrentSession, Problem};
use serde::Serialize;
use utoipa::ToSchema;

/// Whether the RMM component is running.
#[derive(Debug, Serialize, ToSchema)]
pub struct RmmStatus {
    /// Always `rmm`.
    pub component: &'static str,
    /// Always `ok`: a component that is not running does not answer.
    pub status: &'static str,
}

/// The state of the RMM component.
#[utoipa::path(
    get,
    path = "/rmm/status",
    tag = "rmm",
    operation_id = "rmmStatus",
    security(("session" = [])),
    responses(
        (status = OK, description = "The component is running", body = RmmStatus),
        (status = UNAUTHORIZED, description = "No valid session",
            body = Problem, content_type = "application/problem+json"),
        (status = FORBIDDEN, description = "The user may not use administration",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn status(current: CurrentSession) -> ApiResult<Json<RmmStatus>> {
    current.authorize(Action::AdminAccess, Resource::Instance)?;
    Ok(Json(RmmStatus {
        component: "rmm",
        status: "ok",
    }))
}
