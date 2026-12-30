// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Orders to remove Outpost from devices.

use model::{DeviceId, UninstallId, UserId};
use sqlx::PgExecutor;
use uuid::Uuid;

use crate::Error;

/// Orders it for these devices, and says for which: not for those where one
/// waits already, nor for archived ones. One that failed must be
/// [cleared](forget_failed) first.
pub async fn order<'e>(
    ex: impl PgExecutor<'e>,
    devices: &[DeviceId],
    by: UserId,
) -> Result<Vec<DeviceId>, Error> {
    let ids: Vec<Uuid> = devices.iter().map(DeviceId::as_uuid).collect();
    let new: Vec<Uuid> = ids.iter().map(|_| UninstallId::new().as_uuid()).collect();
    let ordered = sqlx::query_scalar!(
        "insert into rmm_uninstalls (id, device_id, created_by)
         select n.id, d.id, $3
         from unnest($1::uuid[], $2::uuid[]) as n (id, device)
         join rmm_devices d on d.id = n.device
         where d.archived_at is null
         for share of d
         on conflict (device_id) where state in ('pending', 'failed') do nothing
         returning device_id",
        &new,
        &ids,
        by.as_uuid(),
    )
    .fetch_all(ex)
    .await?;
    Ok(ordered.into_iter().map(DeviceId::from_uuid).collect())
}

/// An order that waits for its device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Waiting {
    pub id: UninstallId,
    pub device: DeviceId,
}

/// An order that was taken back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cancelled {
    pub id: UninstallId,
    pub device: DeviceId,
    /// It had not failed: the device may have been told of it.
    pub waited: bool,
}

/// Takes back what waits for these devices, and what failed.
pub async fn cancel<'e>(
    ex: impl PgExecutor<'e>,
    devices: &[DeviceId],
) -> Result<Vec<Cancelled>, Error> {
    let ids: Vec<Uuid> = devices.iter().map(DeviceId::as_uuid).collect();
    let rows = sqlx::query!(
        r#"update rmm_uninstalls o
           set state = 'cancelled', reason = null, ended_at = coalesce(o.ended_at, now())
           from rmm_uninstalls before
           where before.id = o.id and o.device_id = any($1) and o.state in ('pending', 'failed')
           returning o.id, o.device_id, before.state = 'pending' as "waited!""#,
        &ids
    )
    .fetch_all(ex)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| Cancelled {
            id: UninstallId::from_uuid(r.id),
            device: DeviceId::from_uuid(r.device_id),
            waited: r.waited,
        })
        .collect())
}

/// Clears what failed on these devices, for it is ordered again.
pub async fn forget_failed<'e>(ex: impl PgExecutor<'e>, devices: &[DeviceId]) -> Result<(), Error> {
    let ids: Vec<Uuid> = devices.iter().map(DeviceId::as_uuid).collect();
    sqlx::query!(
        "update rmm_uninstalls set state = 'cancelled', reason = null
         where device_id = any($1) and state = 'failed'",
        &ids
    )
    .execute(ex)
    .await?;
    Ok(())
}

/// What waits for these devices. Only for devices that trust `key`: others
/// would refuse it.
pub async fn waiting<'e>(
    ex: impl PgExecutor<'e>,
    key: &[u8],
    devices: &[DeviceId],
) -> Result<Vec<Waiting>, Error> {
    let ids: Vec<Uuid> = devices.iter().map(DeviceId::as_uuid).collect();
    let rows = sqlx::query!(
        "select o.id, o.device_id from rmm_uninstalls o
         join rmm_devices d on d.id = o.device_id
         where o.device_id = any($1) and o.state = 'pending' and d.archived_at is null
           and d.command_key = $2",
        &ids,
        key,
    )
    .fetch_all(ex)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| Waiting {
            id: UninstallId::from_uuid(r.id),
            device: DeviceId::from_uuid(r.device_id),
        })
        .collect())
}

/// Who ordered it.
#[derive(Debug, Clone)]
pub struct Ordered {
    pub by: UserId,
    pub user_name: String,
}

/// The device carries it out. `None` if it does not wait any more.
pub async fn started<'e>(
    ex: impl PgExecutor<'e>,
    device: DeviceId,
    id: UninstallId,
) -> Result<Option<Ordered>, Error> {
    let row = sqlx::query!(
        r#"update rmm_uninstalls o set state = 'started', ended_at = now()
         from users u
         where o.id = $1 and o.device_id = $2 and o.state = 'pending' and u.id = o.created_by
         returning o.created_by, btrim(u.first_name || ' ' || u.last_name) as "user_name!""#,
        id.as_uuid(),
        device.as_uuid(),
    )
    .fetch_optional(ex)
    .await?;
    Ok(row.map(|r| Ordered {
        by: UserId::from_uuid(r.created_by),
        user_name: r.user_name,
    }))
}

/// The device cannot; false if it does not wait any more.
pub async fn failed<'e>(
    ex: impl PgExecutor<'e>,
    device: DeviceId,
    id: UninstallId,
    reason: &str,
) -> Result<bool, Error> {
    let done = sqlx::query!(
        "update rmm_uninstalls set state = 'failed', reason = $3, ended_at = now()
         where id = $1 and device_id = $2 and state = 'pending'",
        id.as_uuid(),
        device.as_uuid(),
        reason,
    )
    .execute(ex)
    .await?;
    Ok(done.rows_affected() > 0)
}
