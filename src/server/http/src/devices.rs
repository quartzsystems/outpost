// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Finding the device a request is about, for `rmm` and `remote`.

use authz::{Action, Resource};
use model::{CompanyId, Device, DeviceId};

use crate::{ApiError, ApiResult, CurrentSession};

pub fn no_such_device() -> ApiError {
    ApiError::not_found("No such device.")
}

/// Checks `action` on a company: one the actor cannot access does not exist
/// for them, and nothing in it does.
pub fn authorize_in(
    current: &CurrentSession,
    action: Action,
    company: CompanyId,
    missing: impl Fn() -> ApiError,
) -> ApiResult<()> {
    current
        .authorize(Action::CompanyRead, Resource::Company(company))
        .map_err(|_| missing())?;
    current.authorize(action, Resource::Company(company))
}

/// Reads a device id from the path: its id or its short id.
pub async fn resolve(conn: &mut db::PgConnection, id: &str) -> ApiResult<DeviceId> {
    if let Ok(id) = id.parse::<DeviceId>() {
        return Ok(id);
    }
    let short_id = id.parse::<i64>().map_err(|_| no_such_device())?;
    db::devices::id_for_short_id(conn, short_id)
        .await
        .map_err(missing)
}

/// A device the actor may see, by id or short id.
pub async fn readable(
    conn: &mut db::PgConnection,
    current: &CurrentSession,
    id: &str,
) -> ApiResult<Device> {
    let id = resolve(conn, id).await?;
    let device = db::devices::get(&mut *conn, id).await.map_err(missing)?;
    authorize_in(
        current,
        Action::DeviceRead,
        device.company_id,
        no_such_device,
    )?;
    Ok(device)
}

pub fn missing(e: db::Error) -> ApiError {
    match e {
        db::Error::NotFound => no_such_device(),
        other => other.into(),
    }
}
