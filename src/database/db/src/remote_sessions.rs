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
    /// When whoever was at the device was asked; `None`: nobody was.
    pub asked_at: Option<OffsetDateTime>,
    /// `allowed`, `denied` or `unanswered`.
    pub answer: Option<String>,
    pub answered_at: Option<OffsetDateTime>,
    /// Who was signed in there then; empty: nobody.
    pub asked_person: String,
    /// Whether somebody at the device ended it.
    pub ended_by_person: bool,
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
    /// Whether somebody at the device ended it.
    pub by_person: bool,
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

/// Somebody at the device is asked whether they allow the session.
pub async fn asked<'e>(
    ex: impl PgExecutor<'e>,
    id: RemoteSessionId,
    person: &str,
) -> Result<(), Error> {
    sqlx::query!(
        "update remote_sessions set asked_at = now(), asked_person = $2
         where id = $1 and asked_at is null",
        id.as_uuid(),
        person,
    )
    .execute(ex)
    .await?;
    Ok(())
}

/// That is settled. `false` if it was before: this was about another logon
/// session.
pub async fn answered<'e>(
    ex: impl PgExecutor<'e>,
    id: RemoteSessionId,
    person: &str,
    answer: &str,
) -> Result<bool, Error> {
    let done = sqlx::query!(
        "update remote_sessions
         set asked_at = coalesce(asked_at, now()), answer = $3, answered_at = now(),
             asked_person = $2
         where id = $1 and answer is null",
        id.as_uuid(),
        person,
        answer,
    )
    .execute(ex)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Something that was used in a session, or went from one side to the other.
#[derive(Debug, Clone, Default)]
pub struct Happened {
    pub what: &'static str,
    /// On or off, for what can be switched.
    pub on: Option<bool>,
    pub pages: Option<i32>,
    pub to_device: Option<bool>,
    pub path: Option<String>,
    pub size: Option<i64>,
    pub sha256: Option<Vec<u8>>,
    pub transfer: Option<i64>,
    pub file_index: Option<i64>,
    pub files: Option<i64>,
    pub failed: Option<i64>,
    pub ended: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Event {
    pub id: i64,
    pub at: OffsetDateTime,
    pub what: String,
    pub on: Option<bool>,
    pub pages: Option<i32>,
    pub to_device: Option<bool>,
    pub path: Option<String>,
    pub size: Option<i64>,
    pub files: Option<i64>,
    pub failed: Option<i64>,
    pub ended: Option<String>,
}

/// Notes it. `false` if that was done before.
pub async fn happened<'e>(
    ex: impl PgExecutor<'e>,
    id: RemoteSessionId,
    h: &Happened,
) -> Result<bool, Error> {
    // What a transfer comes to is counted here as well: a device that restarted
    // in the middle of it has forgotten the files before that.
    let done = sqlx::query!(
        "insert into remote_session_events
             (session_id, what, is_on, pages, to_device, path, sha256, transfer, file_index,
              failed, ended, size, files)
         select $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11,
                greatest($12, counted.size), greatest($13, counted.files)
         from (select sum(f.size)::bigint as size, nullif(count(*), 0) as files
               from remote_session_events f
               where $2 = 'transfer' and f.session_id = $1 and f.what = 'file'
                 and f.transfer = $8) counted
         on conflict do nothing",
        id.as_uuid(),
        h.what,
        h.on,
        h.pages,
        h.to_device,
        h.path,
        h.sha256,
        h.transfer,
        h.file_index,
        h.failed,
        h.ended,
        h.size,
        h.files,
    )
    .execute(ex)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// What was used in a session, in the order it was. Of transfers, not each
/// file.
pub async fn events<'e>(ex: impl PgExecutor<'e>, id: RemoteSessionId) -> Result<Vec<Event>, Error> {
    Ok(sqlx::query_as!(
        Event,
        r#"select id, at, what, is_on as "on", pages, to_device, path, size, files, failed, ended
           from remote_session_events
           where session_id = $1 and what <> 'file' order by id"#,
        id.as_uuid(),
    )
    .fetch_all(ex)
    .await?)
}

/// A file that went from one side to the other.
#[derive(Debug, Clone)]
pub struct File {
    pub id: i64,
    pub at: OffsetDateTime,
    pub path: String,
    pub size: i64,
    pub sha256: Option<Vec<u8>>,
}

/// The files of a transfer, which is one of the session's events: at most
/// `limit`, from the one after `after`.
pub async fn files<'e>(
    ex: impl PgExecutor<'e>,
    id: RemoteSessionId,
    event: i64,
    after: i64,
    limit: i64,
) -> Result<Vec<File>, Error> {
    Ok(sqlx::query_as!(
        File,
        r#"select f.id, f.at, coalesce(f.path, '') as "path!", coalesce(f.size, 0) as "size!",
                  f.sha256
           from remote_session_events t
           join remote_session_events f
             on f.session_id = t.session_id and f.what = 'file' and f.transfer = t.transfer
           where t.session_id = $1 and t.id = $2 and t.what = 'transfer' and f.id > $3
           order by f.id limit $4"#,
        id.as_uuid(),
        event,
        after,
        limit,
    )
    .fetch_all(ex)
    .await?)
}

/// A transfer that is over, for the audit log.
#[derive(Debug, Clone)]
pub struct Transfer {
    pub to_device: bool,
    pub folder: String,
    pub files: i64,
    pub size: i64,
    pub failed: i64,
    pub ended: String,
}

/// One of a session's transfers that is over.
pub async fn transfer<'e>(
    ex: impl PgExecutor<'e>,
    id: RemoteSessionId,
    transfer: i64,
) -> Result<Transfer, Error> {
    Ok(sqlx::query_as!(
        Transfer,
        r#"select coalesce(to_device, false) as "to_device!", coalesce(path, '') as "folder!",
                  coalesce(files, 0) as "files!", coalesce(size, 0) as "size!",
                  coalesce(failed, 0) as "failed!", coalesce(ended, '') as "ended!"
           from remote_session_events
           where session_id = $1 and what = 'transfer' and transfer = $2"#,
        id.as_uuid(),
        transfer,
    )
    .fetch_one(ex)
    .await?)
}

/// Ends the transfers of a session that is over without the device having said
/// how they went.
pub async fn end_transfers<'e>(
    ex: impl PgExecutor<'e>,
    id: RemoteSessionId,
) -> Result<Vec<Transfer>, Error> {
    Ok(sqlx::query_as!(
        Transfer,
        r#"insert into remote_session_events
               (session_id, what, to_device, path, size, files, failed, ended, transfer)
           select f.session_id, 'transfer', bool_or(f.to_device),
                  regexp_replace(min(f.path), '[\\/][^\\/]*$', ''), sum(f.size)::bigint,
                  count(*), 0, 'the session ended', f.transfer
           from remote_session_events f
           where f.session_id = $1 and f.what = 'file'
             and not exists (select from remote_session_events t
                             where t.session_id = f.session_id and t.what = 'transfer'
                               and t.transfer = f.transfer)
           group by f.session_id, f.transfer
           on conflict do nothing
           returning coalesce(to_device, false) as "to_device!", coalesce(path, '') as "folder!",
                     coalesce(files, 0) as "files!", coalesce(size, 0) as "size!",
                     coalesce(failed, 0) as "failed!", coalesce(ended, '') as "ended!""#,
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
         set ended_at = now(), waiting_since = null, end_reason = $2, bytes_to_viewer = $3, bytes_to_device = $4,
             ended_by_person = $5
         where id = $1 and ended_at is null",
        id.as_uuid(),
        o.reason,
        o.bytes_to_viewer,
        o.bytes_to_device,
        o.by_person,
    )
    .execute(ex)
    .await?;
    Ok(())
}

/// Those that are open. After a start of the server: sessions do not outlive
/// it.
pub async fn left_open<'e>(ex: impl PgExecutor<'e>) -> Result<Vec<RemoteSessionId>, Error> {
    let ids = sqlx::query_scalar!("select id from remote_sessions where ended_at is null")
        .fetch_all(ex)
        .await?;
    Ok(ids.into_iter().map(RemoteSessionId::from_uuid).collect())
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
                  s.path, s.codec, s.encoder, s.capture, s.lacks_h264, s.asked_at, s.answer,
                  s.answered_at, s.asked_person, s.ended_by_person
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
        asked_at: r.asked_at,
        answer: r.answer,
        answered_at: r.answered_at,
        asked_person: r.asked_person,
        ended_by_person: r.ended_by_person,
    })
    .collect())
}
