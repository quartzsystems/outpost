// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Whose credentials are stored on which device. What they are is known there
//! only, and to nobody.

use model::{DeviceId, OffsetDateTime, UserId};
use sqlx::PgExecutor;

use crate::Error;

#[derive(Debug, Clone)]
pub struct Stored {
    pub user_id: UserId,
    pub user_name: String,
    pub stored_at: OffsetDateTime,
    /// The device is to forget them, and has not said that it did.
    pub forgetting: bool,
}

pub async fn stored<'e>(
    ex: impl PgExecutor<'e>,
    device: DeviceId,
    user: UserId,
) -> Result<(), Error> {
    sqlx::query!(
        "insert into remote_credentials (device_id, user_id) values ($1, $2)
         on conflict (device_id, user_id) do update set stored_at = now(), forget_since = null",
        device.as_uuid(),
        user.as_uuid(),
    )
    .execute(ex)
    .await?;
    Ok(())
}

pub async fn forgotten<'e>(
    ex: impl PgExecutor<'e>,
    device: DeviceId,
    user: UserId,
) -> Result<(), Error> {
    sqlx::query!(
        "delete from remote_credentials where device_id = $1 and user_id = $2",
        device.as_uuid(),
        user.as_uuid(),
    )
    .execute(ex)
    .await?;
    Ok(())
}

/// The device has those of just these users.
pub async fn kept<'e>(
    ex: impl PgExecutor<'e>,
    device: DeviceId,
    users: &[UserId],
) -> Result<(), Error> {
    let users: Vec<uuid::Uuid> = users.iter().map(UserId::as_uuid).collect();
    sqlx::query!(
        "with gone as (
             delete from remote_credentials where device_id = $1 and user_id <> all($2))
         insert into remote_credentials (device_id, user_id)
         select $1, u.id from users u where u.id = any($2)
         on conflict do nothing",
        device.as_uuid(),
        &users,
    )
    .execute(ex)
    .await?;
    Ok(())
}

pub async fn of_device<'e>(
    ex: impl PgExecutor<'e>,
    device: DeviceId,
) -> Result<Vec<Stored>, Error> {
    let rows = sqlx::query!(
        r#"select c.user_id, btrim(u.first_name || ' ' || u.last_name) as "user_name!",
                  c.stored_at, c.forget_since is not null as "forgetting!"
           from remote_credentials c join users u on u.id = c.user_id
           where c.device_id = $1 order by 2, 1"#,
        device.as_uuid(),
    )
    .fetch_all(ex)
    .await?;
    let stored = rows.into_iter().map(|r| Stored {
        user_id: UserId::from_uuid(r.user_id),
        user_name: r.user_name,
        stored_at: r.stored_at,
        forgetting: r.forgetting,
    });
    Ok(stored.collect())
}

/// The device is to forget a user's. `false` if it has none of theirs.
pub async fn forget<'e>(
    ex: impl PgExecutor<'e>,
    device: DeviceId,
    user: UserId,
) -> Result<bool, Error> {
    let done = sqlx::query!(
        "update remote_credentials set forget_since = coalesce(forget_since, now())
         where device_id = $1 and user_id = $2",
        device.as_uuid(),
        user.as_uuid(),
    )
    .execute(ex)
    .await?;
    Ok(done.rows_affected() == 1)
}
