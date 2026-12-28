// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Who opened a terminal on which device, and how that ended.

use std::net::IpAddr;

use model::{CompanyId, DeviceId, OffsetDateTime, TerminalSessionId, UserId};
use sqlx::PgExecutor;

use crate::Error;

#[derive(Debug, Clone)]
pub struct Session {
    pub id: TerminalSessionId,
    pub device_id: DeviceId,
    pub company_id: CompanyId,
    pub user_id: UserId,
    pub user_name: String,
    pub ip: Option<String>,
    pub shell: String,
    pub created_at: OffsetDateTime,
    pub started_at: Option<OffsetDateTime>,
    pub ended_at: Option<OffsetDateTime>,
    pub end_reason: Option<String>,
    pub bytes_typed: i64,
    pub bytes_shown: i64,
}

pub async fn create<'e>(
    ex: impl PgExecutor<'e>,
    id: TerminalSessionId,
    device: DeviceId,
    company: CompanyId,
    user: UserId,
    ip: Option<IpAddr>,
    shell: &str,
) -> Result<(), Error> {
    sqlx::query!(
        "insert into rmm_terminal_sessions (id, device_id, company_id, user_id, ip, shell)
         values ($1, $2, $3, $4, $5::text::inet, $6)",
        id.as_uuid(),
        device.as_uuid(),
        company.as_uuid(),
        user.as_uuid(),
        ip.map(|ip| ip.to_string()),
        shell,
    )
    .execute(ex)
    .await?;
    Ok(())
}

/// The device has the shell running.
pub async fn started<'e>(ex: impl PgExecutor<'e>, id: TerminalSessionId) -> Result<(), Error> {
    sqlx::query!(
        "update rmm_terminal_sessions set started_at = coalesce(started_at, now()) where id = $1",
        id.as_uuid()
    )
    .execute(ex)
    .await?;
    Ok(())
}

pub async fn ended<'e>(
    ex: impl PgExecutor<'e>,
    id: TerminalSessionId,
    reason: &str,
    typed: i64,
    shown: i64,
) -> Result<(), Error> {
    sqlx::query!(
        "update rmm_terminal_sessions
         set ended_at = now(), end_reason = $2, bytes_typed = $3, bytes_shown = $4
         where id = $1 and ended_at is null",
        id.as_uuid(),
        reason,
        typed,
        shown,
    )
    .execute(ex)
    .await?;
    Ok(())
}

/// Ends what a server that stopped left open: terminals do not outlive it.
pub async fn end_all<'e>(ex: impl PgExecutor<'e>) -> Result<u64, Error> {
    Ok(sqlx::query!(
        "update rmm_terminal_sessions set ended_at = now(), end_reason = 'the server stopped'
         where ended_at is null"
    )
    .execute(ex)
    .await?
    .rows_affected())
}

/// A device's sessions in these companies, the latest 200, newest first.
pub async fn of_device<'e>(
    ex: impl PgExecutor<'e>,
    device: DeviceId,
    only: Option<&[CompanyId]>,
) -> Result<Vec<Session>, Error> {
    let only: Option<Vec<uuid::Uuid>> = only.map(|o| o.iter().map(CompanyId::as_uuid).collect());
    Ok(sqlx::query!(
        r#"select t.id, t.device_id, t.company_id, t.user_id, host(t.ip) as ip, t.shell,
                  btrim(u.first_name || ' ' || u.last_name) as "user_name!", t.created_at,
                  t.started_at, t.ended_at, t.end_reason, t.bytes_typed, t.bytes_shown
           from rmm_terminal_sessions t join users u on u.id = t.user_id
           where t.device_id = $1 and ($2::uuid[] is null or t.company_id = any($2))
           order by t.created_at desc limit 200"#,
        device.as_uuid(),
        only.as_deref(),
    )
    .fetch_all(ex)
    .await?
    .into_iter()
    .map(|r| Session {
        id: TerminalSessionId::from_uuid(r.id),
        device_id: DeviceId::from_uuid(r.device_id),
        company_id: CompanyId::from_uuid(r.company_id),
        user_id: UserId::from_uuid(r.user_id),
        user_name: r.user_name,
        ip: r.ip,
        shell: r.shell,
        created_at: r.created_at,
        started_at: r.started_at,
        ended_at: r.ended_at,
        end_reason: r.end_reason,
        bytes_typed: r.bytes_typed,
        bytes_shown: r.bytes_shown,
    })
    .collect())
}
