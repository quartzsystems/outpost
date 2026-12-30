// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The views of the tables of devices that people make for themselves. A view
//! says what is shown of the devices someone may see, never of which.

use std::net::IpAddr;

use authz::{Action, Resource};
use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use http::{
    ApiError, ApiResult, ClientIp, CurrentSession, Problem,
    extract::{Json, Path},
};
use model::{DeviceTable, DeviceViewId, OwnDeviceView};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::Rmm;

/// One of your views.
#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceTableView {
    pub id: Uuid,
    /// Whether it is a tab.
    pub starred: bool,
    #[serde(flatten)]
    pub table: DeviceTable,
}

impl From<OwnDeviceView> for DeviceTableView {
    fn from(v: OwnDeviceView) -> Self {
        Self {
            id: v.id.as_uuid(),
            starred: v.starred,
            table: v.table,
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceTableViews {
    /// The starred ones in the order they were starred, then the others by
    /// name.
    pub items: Vec<DeviceTableView>,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct StarDeviceView {
    pub starred: bool,
}

/// [`db::Error::NotFound`] in words.
pub(crate) fn missing(e: db::Error) -> ApiError {
    match e {
        db::Error::NotFound => ApiError::not_found("No such view."),
        other => other.into(),
    }
}

fn entry<'a>(
    current: &CurrentSession,
    ip: Option<IpAddr>,
    action: &'a str,
    view: &OwnDeviceView,
) -> db::audit::Entry<'a> {
    db::audit::Entry {
        actor_id: Some(current.user().id),
        company_id: None,
        action,
        resource_type: "device_view",
        resource_id: Some(view.id.as_uuid()),
        ip,
        detail: serde_json::json!({ "name": view.table.name }),
    }
}

/// List your own views of the tables of devices.
#[utoipa::path(
    get,
    path = "/rmm/device-views",
    tag = "rmm",
    operation_id = "listDeviceViews",
    security(("session" = [])),
    responses((status = OK, description = "Your views", body = DeviceTableViews))
)]
pub async fn list(
    State(rmm): State<Rmm>,
    current: CurrentSession,
) -> ApiResult<axum::Json<DeviceTableViews>> {
    current.authorize(Action::DeviceList, Resource::Instance)?;
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let views = db::device_views::list(&mut conn, current.user().id).await?;
    Ok(axum::Json(DeviceTableViews {
        items: views.into_iter().map(Into::into).collect(),
    }))
}

/// Add a view, 50 at most. It belongs to you alone.
#[utoipa::path(
    post,
    path = "/rmm/device-views",
    tag = "rmm",
    operation_id = "createDeviceView",
    request_body = DeviceTable,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = CREATED, description = "The new view", body = DeviceTableView),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid input, or one too many",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn create(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Json(body): Json<DeviceTable>,
) -> ApiResult<Response> {
    current.authorize(Action::DeviceList, Resource::Instance)?;
    let table = body.checked()?;
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let view = db::device_views::create(&mut tx, current.user().id, &table).await?;
    db::audit::record(&mut *tx, &entry(&current, ip, "device_view.create", &view)).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    Ok((StatusCode::CREATED, axum::Json(DeviceTableView::from(view))).into_response())
}

/// Replace one of your views. Whether it is starred stays.
#[utoipa::path(
    put,
    path = "/rmm/device-views/{id}",
    tag = "rmm",
    operation_id = "updateDeviceView",
    params(("id" = Uuid, Path, description = "View id")),
    request_body = DeviceTable,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "The view as saved", body = DeviceTableView),
        (status = NOT_FOUND, description = "No such view of yours",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid input",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn update(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<Uuid>,
    Json(body): Json<DeviceTable>,
) -> ApiResult<axum::Json<DeviceTableView>> {
    current.authorize(Action::DeviceList, Resource::Instance)?;
    let table = body.checked()?;
    let id = DeviceViewId::from_uuid(id);
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let view = db::device_views::update(&mut tx, current.user().id, id, &table)
        .await
        .map_err(missing)?;
    db::audit::record(&mut *tx, &entry(&current, ip, "device_view.update", &view)).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(axum::Json(view.into()))
}

/// Make one of your views a tab, after the others, or take it from them.
#[utoipa::path(
    put,
    path = "/rmm/device-views/{id}/star",
    tag = "rmm",
    operation_id = "starDeviceView",
    params(("id" = Uuid, Path, description = "View id")),
    request_body = StarDeviceView,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "The view", body = DeviceTableView),
        (status = NOT_FOUND, description = "No such view of yours",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn star(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<Uuid>,
    Json(body): Json<StarDeviceView>,
) -> ApiResult<axum::Json<DeviceTableView>> {
    current.authorize(Action::DeviceList, Resource::Instance)?;
    let id = DeviceViewId::from_uuid(id);
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let view = db::device_views::star(&mut tx, current.user().id, id, body.starred)
        .await
        .map_err(missing)?;
    let action = if body.starred {
        "device_view.star"
    } else {
        "device_view.unstar"
    };
    db::audit::record(&mut *tx, &entry(&current, ip, action, &view)).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(axum::Json(view.into()))
}

/// Delete one of your views.
#[utoipa::path(
    delete,
    path = "/rmm/device-views/{id}",
    tag = "rmm",
    operation_id = "deleteDeviceView",
    params(("id" = Uuid, Path, description = "View id")),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = NO_CONTENT, description = "Deleted"),
        (status = NOT_FOUND, description = "No such view of yours",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn delete(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    current.authorize(Action::DeviceList, Resource::Instance)?;
    let (user, id) = (current.user().id, DeviceViewId::from_uuid(id));
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let view = db::device_views::get(&mut tx, user, id)
        .await
        .map_err(missing)?;
    db::device_views::delete(&mut tx, user, id)
        .await
        .map_err(missing)?;
    db::audit::record(&mut *tx, &entry(&current, ip, "device_view.delete", &view)).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(StatusCode::NO_CONTENT)
}
