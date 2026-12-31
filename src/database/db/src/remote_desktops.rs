// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Whether a device's screen can be shown, and what it can do in a session, as
//! its remote agent said last. [`crate::devices`] reads the first with the
//! rest of a device.

use model::{DeviceId, RemoteDesktop};
use sqlx::PgExecutor;

use crate::Error;

/// What a device can do, or why not (empty if it can).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Ability {
    pub can: String,
    pub unavailable: String,
}

/// Notes what a device said; `false` if that is nothing new.
pub async fn set<'e>(
    ex: impl PgExecutor<'e>,
    device: DeviceId,
    desktop: &RemoteDesktop,
    abilities: &[Ability],
) -> Result<bool, Error> {
    let missing: Vec<_> = desktop.missing.iter().map(ToString::to_string).collect();
    let abilities = serde_json::to_value(abilities).map_err(|e| Error::Corrupt(e.to_string()))?;
    let done = sqlx::query!(
        "insert into remote_desktops as r (device_id, state, missing, reason, abilities)
         values ($1, $2, $3, $4, $5)
         on conflict (device_id) do update
         set state = $2, missing = $3, reason = $4, abilities = $5, updated_at = now()
         where (r.state, r.missing, r.reason, r.abilities) is distinct from ($2, $3, $4, $5)",
        device.as_uuid(),
        desktop.state.as_str(),
        &missing,
        desktop.reason,
        abilities,
    )
    .execute(ex)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Empty for a device whose agent has not said it.
pub async fn abilities<'e>(
    ex: impl PgExecutor<'e>,
    device: DeviceId,
) -> Result<Vec<Ability>, Error> {
    let found = sqlx::query_scalar!(
        "select abilities from remote_desktops where device_id = $1",
        device.as_uuid(),
    )
    .fetch_optional(ex)
    .await?;
    found.map_or(Ok(Vec::new()), |found| {
        serde_json::from_value(found).map_err(|e| Error::Corrupt(e.to_string()))
    })
}
