// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Remote desktop sessions: who had one with which device, and how it ended.

use std::net::IpAddr;

use model::{CompanyId, DeviceId, OffsetDateTime, RemoteSessionId, UserId};
use sqlx::PgExecutor;

use crate::Error;

#[derive(Debug, Clone)]
pub struct Session {
    pub id: RemoteSessionId,
    pub device_id: DeviceId,
    pub company_id: CompanyId,
    pub user_id: UserId,
    pub user_name: String,
    pub ip: Option<String>,
    pub created_at: OffsetDateTime,
    pub started_at: Option<OffsetDateTime>,
    /// Since when the device is awaited that restarts for the session.
    pub waiting_since: Option<OffsetDateTime>,
    pub ended_at: Option<OffsetDateTime>,
    pub end_reason: Option<String>,
    pub bytes_to_viewer: i64,
    pub bytes_to_device: i64,
    pub path: String,
    /// `h264`, `tiles` or `plain`; empty until the device has said.
    pub codec: String,
    pub encoder: String,
    pub capture: String,
    /// `device` or `viewer`, whichever has no H.264; else empty.
    pub lacks_h264: String,
}

/// `Conflict` if the device has one already.
pub async fn create<'e>(
    ex: impl PgExecutor<'e>,
    id: RemoteSessionId,
    device: DeviceId,
    company: CompanyId,
    user: UserId,
    ip: Option<IpAddr>,
) -> Result<(), Error> {
    sqlx::query!(
        "insert into remote_sessions (id, device_id, company_id, user_id, ip)
         values ($1, $2, $3, $4, $5::text::inet)",
        id.as_uuid(),
        device.as_uuid(),
        company.as_uuid(),
        user.as_uuid(),
        ip.map(|ip| ip.to_string()),
    )
    .execute(ex)
    .await
    .map_err(|e| match &e {
        sqlx::Error::Database(d) if d.constraint() == Some("remote_sessions_open_key") => {
            Error::Conflict("the device has a remote session")
        }
        _ => e.into(),
    })?;
    Ok(())
}

/// The viewer and the device are joined, for the first time or again.
pub async fn started<'e>(ex: impl PgExecutor<'e>, id: RemoteSessionId) -> Result<(), Error> {
    sqlx::query!(
        "update remote_sessions set started_at = coalesce(started_at, now()) where id = $1",
        id.as_uuid()
    )
    .execute(ex)
    .await?;
    Ok(())
}

/// The device restarts for the session, or is back.
pub async fn waiting<'e>(
    ex: impl PgExecutor<'e>,
    id: RemoteSessionId,
    waits: bool,
) -> Result<(), Error> {
    sqlx::query!(
        "update remote_sessions set waiting_since = case when $2 then now() end where id = $1",
        id.as_uuid(),
        waits,
    )
    .execute(ex)
    .await?;
    Ok(())
}

/// How a session went, in all.
#[derive(Debug, Clone, Default)]
pub struct Outcome {
    pub reason: String,
    pub bytes_to_viewer: i64,
    pub bytes_to_device: i64,
}

/// What the pictures of a session are made with, as the device says.
#[derive(Debug, Clone, Copy)]
pub struct About<'a> {
    pub codec: &'a str,
    pub encoder: &'a str,
    pub capture: &'a str,
    pub lacks_h264: &'a str,
}

/// How the device goes about a session now.
pub async fn about<'e>(
    ex: impl PgExecutor<'e>,
    id: RemoteSessionId,
    about: &About<'_>,
) -> Result<(), Error> {
    sqlx::query!(
        "update remote_sessions set codec = $2, encoder = $3, capture = $4, lacks_h264 = $5
         where id = $1",
        id.as_uuid(),
        about.codec,
        about.encoder,
        about.capture,
        about.lacks_h264,
    )
    .execute(ex)
    .await?;
    Ok(())
}

/// Something that was used in a session.
#[derive(Debug, Clone)]
pub struct Event {
    pub at: OffsetDateTime,
    pub what: String,
    /// On or off, for what can be switched.
    pub on: Option<bool>,
}

pub async fn happened<'e>(
    ex: impl PgExecutor<'e>,
    id: RemoteSessionId,
    what: &str,
    on: Option<bool>,
) -> Result<(), Error> {
    sqlx::query!(
        "insert into remote_session_events (session_id, what, is_on) values ($1, $2, $3)",
        id.as_uuid(),
        what,
        on,
    )
    .execute(ex)
    .await?;
    Ok(())
}

/// What was used in a session, in the order it was.
pub async fn events<'e>(ex: impl PgExecutor<'e>, id: RemoteSessionId) -> Result<Vec<Event>, Error> {
    Ok(sqlx::query_as!(
        Event,
        r#"select at, what, is_on as "on" from remote_session_events
           where session_id = $1 order by id"#,
        id.as_uuid(),
    )
    .fetch_all(ex)
    .await?)
}

pub async fn ended<'e>(
    ex: impl PgExecutor<'e>,
    id: RemoteSessionId,
    o: &Outcome,
) -> Result<(), Error> {
    sqlx::query!(
        "update remote_sessions
         set ended_at = now(), waiting_since = null, end_reason = $2, bytes_to_viewer = $3, bytes_to_device = $4
         where id = $1 and ended_at is null",
        id.as_uuid(),
        o.reason,
        o.bytes_to_viewer,
        o.bytes_to_device,
    )
    .execute(ex)
    .await?;
    Ok(())
}

/// Ends what a server that stopped left open: sessions do not outlive it.
pub async fn end_all<'e>(ex: impl PgExecutor<'e>) -> Result<u64, Error> {
    Ok(sqlx::query!(
        "update remote_sessions
         set ended_at = now(), waiting_since = null, end_reason = 'the server stopped'
         where ended_at is null"
    )
    .execute(ex)
    .await?
    .rows_affected())
}

/// One session, or a device's in these companies, the latest 200, newest
/// first.
pub async fn find<'e>(
    ex: impl PgExecutor<'e>,
    id: Option<RemoteSessionId>,
    device: Option<DeviceId>,
    only: Option<&[CompanyId]>,
) -> Result<Vec<Session>, Error> {
    let only: Option<Vec<uuid::Uuid>> = only.map(|o| o.iter().map(CompanyId::as_uuid).collect());
    Ok(sqlx::query!(
        r#"select s.id, s.device_id, s.company_id, s.user_id, host(s.ip) as ip,
                  btrim(u.first_name || ' ' || u.last_name) as "user_name!", s.created_at,
                  s.started_at, s.waiting_since, s.ended_at, s.end_reason, s.bytes_to_viewer, s.bytes_to_device,
                  s.path, s.codec, s.encoder, s.capture, s.lacks_h264
           from remote_sessions s join users u on u.id = s.user_id
           where ($1::uuid is null or s.id = $1) and ($2::uuid is null or s.device_id = $2)
             and ($3::uuid[] is null or s.company_id = any($3))
           order by s.created_at desc limit 200"#,
        id.map(|i| i.as_uuid()),
        device.map(|d| d.as_uuid()),
        only.as_deref(),
    )
    .fetch_all(ex)
    .await?
    .into_iter()
    .map(|r| Session {
        id: RemoteSessionId::from_uuid(r.id),
        device_id: DeviceId::from_uuid(r.device_id),
        company_id: CompanyId::from_uuid(r.company_id),
        user_id: UserId::from_uuid(r.user_id),
        user_name: r.user_name,
        ip: r.ip,
        created_at: r.created_at,
        started_at: r.started_at,
        waiting_since: r.waiting_since,
        ended_at: r.ended_at,
        end_reason: r.end_reason,
        bytes_to_viewer: r.bytes_to_viewer,
        bytes_to_device: r.bytes_to_device,
        path: r.path,
        codec: r.codec,
        encoder: r.encoder,
        capture: r.capture,
        lacks_h264: r.lacks_h264,
    })
    .collect())
}
