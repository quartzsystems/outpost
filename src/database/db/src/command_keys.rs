// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The keys this instance signs with what devices are to do. Their private
//! halves are stored sealed; whoever loads them opens them.

use model::DeviceId;
use sqlx::{PgConnection, PgExecutor, PgPool};
use uuid::Uuid;

use crate::Error;

/// A command key as stored.
#[derive(Debug, Clone)]
pub struct Stored {
    /// The associated data of `sealed`.
    pub id: Uuid,
    pub public_key: Vec<u8>,
    pub sealed: Vec<u8>,
    /// Another has taken its place.
    pub retired: bool,
}

/// Every key, the current one first.
pub async fn all<'e>(ex: impl PgExecutor<'e>) -> Result<Vec<Stored>, Error> {
    Ok(sqlx::query!(
        r#"select id, public_key, sealed, retired_at is not null as "retired!"
           from rmm_command_keys order by retired_at desc nulls first"#
    )
    .fetch_all(ex)
    .await?
    .into_iter()
    .map(|r| Stored {
        id: r.id,
        public_key: r.public_key,
        sealed: r.sealed,
        retired: r.retired,
    })
    .collect())
}

/// Stores a new instance's key, unless another process was faster.
pub async fn create_first(
    pool: &PgPool,
    id: Uuid,
    public_key: &[u8],
    sealed: &[u8],
) -> Result<(), Error> {
    sqlx::query!(
        "insert into rmm_command_keys (id, public_key, sealed) values ($1, $2, $3)
         on conflict do nothing",
        id,
        public_key,
        sealed,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Puts a new key in the current one's place.
pub async fn replace(
    conn: &mut PgConnection,
    id: Uuid,
    public_key: &[u8],
    sealed: &[u8],
) -> Result<(), Error> {
    sqlx::query!("update rmm_command_keys set retired_at = now() where retired_at is null")
        .execute(&mut *conn)
        .await?;
    sqlx::query!(
        "insert into rmm_command_keys (id, public_key, sealed) values ($1, $2, $3)",
        id,
        public_key,
        sealed,
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Deletes the former keys no device trusts any more.
pub async fn forget_unused(pool: &PgPool) -> Result<u64, Error> {
    Ok(sqlx::query!(
        "delete from rmm_command_keys k where retired_at is not null
         and not exists (select 1 from rmm_devices d
                         where d.command_key = k.public_key and d.archived_at is null)"
    )
    .execute(pool)
    .await?
    .rows_affected())
}

/// Notes the key a device trusts.
pub async fn trusted<'e>(
    ex: impl PgExecutor<'e>,
    device: DeviceId,
    public_key: &[u8],
) -> Result<(), Error> {
    sqlx::query!(
        "update rmm_devices set command_key = $2
         where id = $1 and command_key is distinct from $2",
        device.as_uuid(),
        public_key,
    )
    .execute(ex)
    .await?;
    Ok(())
}
