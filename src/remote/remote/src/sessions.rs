// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Remote desktop sessions: asking for one, its viewer's ticket, who had one,
//! and the connections of both sides.

use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use authz::Action;
use axum::{
    extract::{
        State, WebSocketUpgrade,
        ws::{Message, WebSocket, rejection::WebSocketUpgradeRejection},
    },
    http::StatusCode,
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use http::{
    ApiError, ApiResult, ClientIp, CurrentSession, Problem,
    agents::agent_url,
    devices::{authorize_in, no_such_device, readable},
    extract::{Path, Query},
};
use model::{
    AgentKind, AskPermission, CommunicatorSettings, CompanyId, DeviceId, OffsetDateTime,
    RemoteSessionId, Unanswered, UserId,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use signing::Role;
use tokio::{
    sync::mpsc,
    time::{Instant, sleep, timeout},
};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;
use wire::{
    AgentMessage, HANDSHAKE_LIMIT, agent_message,
    remote::{
        AtDevice, Ended, Frame, MAX_FRAME_BYTES, Relay, UpdateFirst, ViewerHello, at_device::Ask,
        relay, viewer_hello::Who,
    },
};

use crate::{
    Remote,
    relay::Session,
    viewers::{self, ViewerDownload},
};

/// For how long a ticket that is no longer good is told from one that never
/// was.
const REMEMBERED: Duration = Duration::from_secs(3600);
/// For one's own session, whose viewer is gone, to make way for the next.
const MAKE_WAY: Duration = Duration::from_secs(3);

/// What reaches a session's task.
pub enum Event {
    Viewer(Box<Arrived>),
    Device(Box<WebSocket>),
    End(String),
}

/// A viewer that has shown its ticket, or that it had one.
pub struct Arrived {
    pub socket: WebSocket,
    pub key: Vec<u8>,
    pub ip: Option<IpAddr>,
}

pub struct Open {
    pub device: DeviceId,
    pub user: UserId,
    /// The hash of what a viewer that lost its connection shows.
    pub secret: Option<[u8; 32]>,
    /// What the device has to show, once it has been asked.
    pub signature: Option<Vec<u8>>,
    pub has_viewer: bool,
    pub events: mpsc::UnboundedSender<Event>,
}

/// A viewer's ticket: what is left of it once it was used is only that.
struct Ticket {
    session: RemoteSessionId,
    device: DeviceId,
    company: CompanyId,
    user: UserId,
    made: Instant,
    used: bool,
}

/// Every open session, and the tickets of the last hour by their hash.
#[derive(Clone, Default)]
pub struct Sessions(Arc<Inner>);

#[derive(Default)]
struct Inner {
    open: Mutex<HashMap<RemoteSessionId, Open>>,
    tickets: Mutex<HashMap<[u8; 32], Ticket>>,
}

/// Why a ticket is not good.
enum BadTicket {
    Unknown,
    Known(
        &'static str,
        Box<(RemoteSessionId, DeviceId, CompanyId, UserId)>,
    ),
}

impl Sessions {
    pub fn open(&self) -> MutexGuard<'_, HashMap<RemoteSessionId, Open>> {
        self.0.open.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn tickets(&self) -> MutexGuard<'_, HashMap<[u8; 32], Ticket>> {
        self.0.tickets.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Ends the sessions of which this is true.
    pub fn end_where(&self, reason: &str, which: impl Fn(&RemoteSessionId, &Open) -> bool) {
        for (_, open) in self.open().iter().filter(|(id, o)| which(id, o)) {
            let _ = open.events.send(Event::End(reason.to_owned()));
        }
    }

    fn ticket(
        &self,
        session: RemoteSessionId,
        device: DeviceId,
        company: CompanyId,
        user: UserId,
    ) -> Result<String, signing_error::Random> {
        let secret = secret()?;
        let mut tickets = self.tickets();
        tickets.retain(|_, t| t.made.elapsed() < REMEMBERED);
        tickets.insert(
            signing::sha256(secret.as_bytes()),
            Ticket {
                session,
                device,
                company,
                user,
                made: Instant::now(),
                used: false,
            },
        );
        Ok(secret)
    }

    /// Takes a ticket, which is then used up.
    fn redeem(&self, ticket: &str, good_for: Duration) -> Result<RemoteSessionId, BadTicket> {
        // Looked up by its hash: how long that takes says nothing about it.
        let mut tickets = self.tickets();
        let t = tickets
            .get_mut(&signing::sha256(ticket.as_bytes()))
            .ok_or(BadTicket::Unknown)?;
        let whose = || Box::new((t.session, t.device, t.company, t.user));
        if t.used {
            return Err(BadTicket::Known("it was used before", whose()));
        }
        if t.made.elapsed() > good_for {
            return Err(BadTicket::Known("it has expired", whose()));
        }
        t.used = true;
        Ok(t.session)
    }
}

pub mod signing_error {
    #[derive(Debug, thiserror::Error)]
    #[error("the system's random number generator failed")]
    pub struct Random;
}

/// 32 random bytes, as they are put into a link.
pub fn secret() -> Result<String, signing_error::Random> {
    let mut secret = [0u8; 32];
    getrandom::fill(&mut secret).map_err(|_| signing_error::Random)?;
    Ok(URL_SAFE_NO_PAD.encode(secret))
}

/// What opens the viewer.
#[derive(Debug, Serialize, ToSchema)]
pub struct NewRemoteSession {
    pub id: Uuid,
    /// The address that opens the viewer on this session. Good once, for 60
    /// seconds.
    pub link: String,
    #[serde(with = "time::serde::rfc3339")]
    pub expires_at: OffsetDateTime,
    /// The viewers to be had from this server, for whoever has none yet.
    pub viewers: Vec<ViewerDownload>,
}

/// The user of a session.
#[derive(Debug, Serialize, ToSchema)]
pub struct RemoteSessionUser {
    pub id: Uuid,
    pub name: String,
}

/// Who had a remote desktop session, and how it ended.
#[derive(Debug, Serialize, ToSchema)]
pub struct RemoteSessionView {
    pub id: Uuid,
    pub device_id: Uuid,
    pub user: RemoteSessionUser,
    /// The address it was asked for from.
    #[schema(required = true)]
    pub ip: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    /// When viewer and device were first joined; null if they never were.
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub started_at: Option<OffsetDateTime>,
    /// Since when the device is awaited, which restarts for the session.
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub waiting_since: Option<OffsetDateTime>,
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub ended_at: Option<OffsetDateTime>,
    #[schema(required = true)]
    pub end_reason: Option<String>,
    pub bytes_to_viewer: i64,
    pub bytes_to_device: i64,
    /// How the two reached each other: `relay`, through this server.
    pub path: String,
    /// What the pictures were sent as: `h264`, `tiles`, which is Outpost's own,
    /// or `plain`; empty until the device has said.
    pub codec: String,
    /// Why it is not H.264: `device` or `viewer`, whichever has none; else
    /// empty.
    pub lacks_h264: String,
    /// What the device encoded and captured with; empty until it has said.
    pub encoder: String,
    pub capture: String,
    /// When whoever was at the device was asked whether they allow it; null if
    /// nobody was.
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub asked_at: Option<OffsetDateTime>,
    /// `allowed`, `denied` or `unanswered`; null until that is settled.
    #[schema(required = true)]
    pub answer: Option<String>,
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub answered_at: Option<OffsetDateTime>,
    /// Who was signed in at the device then; empty: nobody.
    pub asked_person: String,
    /// Whether somebody at the device ended the session.
    pub ended_by_person: bool,
}

impl From<db::remote_sessions::Session> for RemoteSessionView {
    fn from(s: db::remote_sessions::Session) -> Self {
        Self {
            id: s.id.as_uuid(),
            device_id: s.device_id.as_uuid(),
            user: RemoteSessionUser {
                id: s.user_id.as_uuid(),
                name: s.user_name,
            },
            ip: s.ip,
            created_at: s.created_at,
            started_at: s.started_at,
            waiting_since: s.waiting_since,
            ended_at: s.ended_at,
            end_reason: s.end_reason,
            bytes_to_viewer: s.bytes_to_viewer,
            bytes_to_device: s.bytes_to_device,
            path: s.path,
            codec: s.codec,
            lacks_h264: s.lacks_h264,
            encoder: s.encoder,
            capture: s.capture,
            asked_at: s.asked_at,
            answer: s.answer,
            answered_at: s.answered_at,
            asked_person: s.asked_person,
            ended_by_person: s.ended_by_person,
        }
    }
}

/// Something that was used in a session, or a transfer of files.
#[derive(Debug, Serialize, ToSchema)]
pub struct RemoteSessionEvent {
    pub id: i64,
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    /// `suspend_input`, `block_input`, `blank_screens`, `stay_awake`,
    /// `share_clipboard`, `secure_attention`, `lock_screen`, `type_clipboard`, `restart`,
    /// `restart_safe_mode`, `returned` (the device, after a restart), `printing`,
    /// `printed`, `sound`, `share_screen`, `screenshot`, `transfer`,
    /// `credentials_stored`, `credentials_sent`, `credentials_forgotten` or
    /// `permission` (asked again, for another logon session on the device).
    pub what: String,
    /// On or off, for what can be switched.
    #[schema(required = true)]
    pub on: Option<bool>,
    /// How much was printed.
    #[schema(required = true)]
    pub pages: Option<i32>,
    /// Of `transfer`; else null.
    #[schema(required = true)]
    pub transfer: Option<RemoteTransfer>,
}

/// Files that went from one side of a session to the other.
#[derive(Debug, Serialize, ToSchema)]
pub struct RemoteTransfer {
    pub to_device: bool,
    /// On the device: where they went, or came from.
    pub folder: String,
    /// Those that arrived.
    pub files: i64,
    pub bytes: i64,
    /// Those that did not.
    pub failed: i64,
    /// `done`, `cancelled`, or why it could not go on.
    pub ended: String,
}

impl From<db::remote_sessions::Event> for RemoteSessionEvent {
    fn from(e: db::remote_sessions::Event) -> Self {
        let transfer = (e.what == "transfer").then(|| RemoteTransfer {
            to_device: e.to_device.unwrap_or_default(),
            folder: e.path.unwrap_or_default(),
            files: e.files.unwrap_or_default(),
            bytes: e.size.unwrap_or_default(),
            failed: e.failed.unwrap_or_default(),
            ended: e.ended.unwrap_or_default(),
        });
        Self {
            id: e.id,
            at: e.at,
            what: e.what,
            on: e.on,
            pages: e.pages,
            transfer,
        }
    }
}

/// A file that arrived whole.
#[derive(Debug, Serialize, ToSchema)]
pub struct RemoteFile {
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    /// On the device.
    pub path: String,
    pub size: i64,
    /// SHA-256 of what arrived, in hexadecimal digits.
    pub sha256: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RemoteFileList {
    pub items: Vec<RemoteFile>,
    /// For the ones after these; null if there are none.
    #[schema(required = true)]
    pub next: Option<i64>,
}

#[derive(Debug, Deserialize, IntoParams)]
pub struct RemoteFilesQuery {
    /// What the page before said as `next`.
    #[serde(default)]
    pub after: i64,
}

const FILES_PER_PAGE: usize = 200;

/// A session, with what was used in it.
#[derive(Debug, Serialize, ToSchema)]
pub struct RemoteSessionDetail {
    #[serde(flatten)]
    pub session: RemoteSessionView,
    /// In the order they happened, the first 1,000.
    pub events: Vec<RemoteSessionEvent>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RemoteSessionList {
    pub items: Vec<RemoteSessionView>,
}

fn no_such_session() -> ApiError {
    ApiError::not_found("No such remote session.")
}

pub fn audit<'a>(
    user: Option<UserId>,
    company: CompanyId,
    ip: Option<IpAddr>,
    action: &'a str,
    device: DeviceId,
    detail: serde_json::Value,
) -> db::audit::Entry<'a> {
    db::audit::Entry {
        actor_id: user,
        company_id: Some(company),
        action,
        resource_type: "device",
        resource_id: Some(device.as_uuid()),
        ip,
        detail,
    }
}

/// The name of the device's policy if that has Remote Access off.
pub async fn turned_off(
    conn: &mut db::PgConnection,
    device: DeviceId,
) -> Result<Option<String>, db::Error> {
    let (_, policies) = db::policies::effective(conn, &[device]).await?;
    Ok(policies
        .into_iter()
        .find(|p| p.content.endpoint().is_some_and(|s| !s.remote_access))
        .map(|p| p.name))
}

/// What whoever is at the device is asked and told, by its Communicator policy;
/// `None` without one.
pub async fn at_device(
    conn: &mut db::PgConnection,
    device: DeviceId,
) -> Result<Option<AtDevice>, db::Error> {
    let (of, policies) = db::communicators::of_devices(conn, &[device]).await?;
    let found = of
        .first()
        .and_then(|of| Some((of, policies.get(&of.policy?)?)));
    Ok(found.map(|(of, policy)| {
        let CommunicatorSettings { tray, sessions, .. } = &policy.settings;
        AtDevice {
            ask: match sessions.ask {
                AskPermission::Never => Ask::Never,
                AskPermission::SignedIn => Ask::SignedIn,
                AskPermission::Always => Ask::Always,
            }
            .into(),
            wait_seconds: sessions.wait_seconds,
            allow_unanswered: sessions.unanswered == Unanswered::Allow,
            support: tray.name_for(&of.company, of.device_name()),
            message: sessions.message.clone(),
            notify_start: sessions.notify_start,
            show_who: sessions.show_who,
            banner: sessions.banner,
            may_end: sessions.may_end,
            notify_end: sessions.notify_end,
        }
    }))
}

pub const TOO_OLD_TO_ASK: &str = "Needs a newer agent to ask for permission";

/// Whether the device would have to ask, and its agent does not know how: it
/// would begin the session as if nobody had to be asked.
pub async fn cannot_ask(
    conn: &mut db::PgConnection,
    device: DeviceId,
    says: Option<&AtDevice>,
) -> Result<bool, db::Error> {
    if says.is_none_or(|s| s.ask() == Ask::Never) {
        return Ok(false);
    }
    let abilities = db::remote_desktops::abilities(conn, device).await?;
    Ok(!abilities.iter().any(|a| a.can == "ask_permission"))
}

/// Start a remote desktop session with a device that is online. Open
/// the link it answers with to have the viewer join.
#[utoipa::path(
    post,
    path = "/remote/devices/{id}/sessions",
    tag = "remote",
    operation_id = "startRemoteSession",
    params(("id" = String, Path, description = "Device id or short id")),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = CREATED, description = "What opens the viewer", body = NewRemoteSession),
        (status = FORBIDDEN, description = "Needs remote.connect",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such device",
            body = Problem, content_type = "application/problem+json"),
        (status = CONFLICT,
            description = "Its screen cannot be shown (`not_possible`), its policy has Remote \
                Access off (`remote_access_off`), its remote agent is offline (`offline`) or \
                too old to ask for permission as its policy wants (`needs_newer_agent`), \
                somebody has a session with it (`in_use`), or this server has no https:// \
                site URL (`site_url_required`)",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn create(
    State(remote): State<Remote>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let mut conn = remote.pool.acquire().await.map_err(ApiError::internal)?;
    let device = readable(&mut conn, &current, &id).await?;
    authorize_in(
        &current,
        Action::RemoteConnect,
        device.company_id,
        no_such_device,
    )?;
    if !device.remote_desktop.can_begin() {
        let why = device.remote_desktop.note().unwrap_or_default();
        return Err(ApiError::conflict(
            "not_possible",
            format!("{}.", why.trim_end_matches('.')),
        ));
    }
    if let Some(policy) = turned_off(&mut conn, device.id).await? {
        return Err(ApiError::conflict(
            "remote_access_off",
            format!("The policy {policy} has Remote Access off."),
        ));
    }
    if device.archived_at.is_some() || !remote.agents.is_online(device.id, AgentKind::Remote) {
        return Err(ApiError::conflict(
            "offline",
            "The device's remote agent is offline.",
        ));
    }
    let says = at_device(&mut conn, device.id).await?;
    if cannot_ask(&mut conn, device.id, says.as_ref()).await? {
        return Err(ApiError::conflict(
            "needs_newer_agent",
            format!("{TOO_OLD_TO_ASK}."),
        ));
    }
    let site_url = db::settings::branding(&mut *conn).await?.site_url;
    let host = agent_url(site_url.as_deref())
        .and_then(signing::host_of)
        .ok_or_else(|| {
            ApiError::conflict(
                "site_url_required",
                "Set this server's https:// site URL first: the viewer connects to it.",
            )
        })?;
    drop(conn);

    let user = current.user().id;
    remote.make_way(device.id, user).await;
    let id = RemoteSessionId::new();
    let mut tx = remote.pool.begin().await.map_err(ApiError::internal)?;
    db::remote_sessions::create(&mut *tx, id, device.id, device.company_id, user, ip)
        .await
        .map_err(|e| match e {
            db::Error::Conflict(_) => ApiError::conflict(
                "in_use",
                match remote.agents.remote_user(device.id) {
                    Some(u) => format!("{} has a session with this device.", u.name),
                    None => "Somebody is starting a session with this device.".to_owned(),
                },
            ),
            other => other.into(),
        })?;
    let detail = json!({ "session": id, "name": device.facts.host_name });
    db::audit::record(
        &mut *tx,
        &audit(
            Some(user),
            device.company_id,
            ip,
            "remote.start",
            device.id,
            detail,
        ),
    )
    .await?;
    let ticket = remote
        .sessions
        .ticket(id, device.id, device.company_id, user)
        .map_err(ApiError::internal)?;
    let (events, inbox) = mpsc::unbounded_channel();
    remote.sessions.open().insert(
        id,
        Open {
            device: device.id,
            user,
            secret: None,
            signature: None,
            has_viewer: false,
            events,
        },
    );
    // From here on the task takes it off the list, whatever happens.
    let session = Session::new(&remote, id, &device, current.user(), ip);
    tx.commit().await.map_err(ApiError::internal)?;
    tokio::spawn(session.run(inbox));
    Ok((
        StatusCode::CREATED,
        axum::Json(NewRemoteSession {
            id: id.as_uuid(),
            link: format!(
                "outpost://session?server={}&ticket={ticket}",
                host.replace('[', "%5B").replace(']', "%5D")
            ),
            expires_at: OffsetDateTime::now_utc() + remote.limits.ticket,
            viewers: viewers::offered(&remote.files),
        }),
    )
        .into_response())
}

impl Remote {
    /// Ends the user's own session with a device if its viewer is gone, and
    /// waits until it has: they closed it, or it was lost, and start again.
    async fn make_way(&self, device: DeviceId, user: UserId) {
        let mine = |o: &Open| o.device == device && o.user == user && !o.has_viewer;
        self.sessions
            .end_where("the user started another", |_, o| mine(o));
        let gone = async {
            while self.sessions.open().values().any(mine) {
                sleep(Duration::from_millis(20)).await;
            }
        };
        let _ = timeout(MAKE_WAY, gone).await;
    }

    /// Records that somebody came with a ticket that was good once.
    async fn ticket_refused(&self, ip: Option<IpAddr>, why: &str, bad: &BadTicket) {
        tracing::warn!(?ip, why, "refused a viewer's ticket");
        let BadTicket::Known(_, whose) = bad else {
            return;
        };
        let (session, device, company, user) = **whose;
        let detail = json!({ "session": session, "reason": why, "ticket_of": user });
        let entry = audit(None, company, ip, "remote.ticket_refused", device, detail);
        if let Err(e) = db::audit::record(&self.pool, &entry).await {
            tracing::error!(error = %e, "recording a refused ticket failed");
        }
    }
}

/// List who had a remote desktop session with a device, the latest 200, newest
/// first.
#[utoipa::path(
    get,
    path = "/remote/devices/{id}/sessions",
    tag = "remote",
    operation_id = "listRemoteSessions",
    params(("id" = String, Path, description = "Device id or short id")),
    security(("session" = [])),
    responses(
        (status = OK, description = "The sessions", body = RemoteSessionList),
        (status = NOT_FOUND, description = "No such device",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn list(
    State(remote): State<Remote>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<axum::Json<RemoteSessionList>> {
    let mut conn = remote.pool.acquire().await.map_err(ApiError::internal)?;
    let device = readable(&mut conn, &current, &id).await?;
    authorize_in(
        &current,
        Action::RemoteSessionRead,
        device.company_id,
        no_such_device,
    )?;
    let only = current.companies();
    let found =
        db::remote_sessions::find(&mut *conn, None, Some(device.id), only.as_deref()).await?;
    Ok(axum::Json(RemoteSessionList {
        items: found.into_iter().map(Into::into).collect(),
    }))
}

async fn stored(remote: &Remote, id: Uuid) -> ApiResult<db::remote_sessions::Session> {
    let id = RemoteSessionId::from_uuid(id);
    db::remote_sessions::find(&remote.pool, Some(id), None, None)
        .await?
        .pop()
        .ok_or_else(no_such_session)
}

/// Get one remote desktop session, with what was used in it.
#[utoipa::path(
    get,
    path = "/remote/sessions/{id}",
    tag = "remote",
    operation_id = "getRemoteSession",
    params(("id" = Uuid, Path, description = "Remote session id")),
    security(("session" = [])),
    responses(
        (status = OK, description = "The session", body = RemoteSessionDetail),
        (status = NOT_FOUND, description = "No such session",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn get(
    State(remote): State<Remote>,
    current: CurrentSession,
    Path(id): Path<Uuid>,
) -> ApiResult<axum::Json<RemoteSessionDetail>> {
    let session = stored(&remote, id).await?;
    authorize_in(
        &current,
        Action::RemoteSessionRead,
        session.company_id,
        no_such_session,
    )?;
    let events = db::remote_sessions::events(&remote.pool, session.id).await?;
    Ok(axum::Json(RemoteSessionDetail {
        session: session.into(),
        events: events.into_iter().map(Into::into).collect(),
    }))
}

/// List the files of a transfer, which is one of a session's events, 200 at a
/// time.
#[utoipa::path(
    get,
    path = "/remote/sessions/{id}/transfers/{event}/files",
    tag = "remote",
    operation_id = "listRemoteTransferFiles",
    params(
        ("id" = Uuid, Path, description = "Remote session id"),
        ("event" = i64, Path, description = "The id of the event"),
        RemoteFilesQuery,
    ),
    security(("session" = [])),
    responses(
        (status = OK, description = "The files", body = RemoteFileList),
        (status = NOT_FOUND, description = "No such session",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn files(
    State(remote): State<Remote>,
    current: CurrentSession,
    Path((id, event)): Path<(Uuid, i64)>,
    Query(query): Query<RemoteFilesQuery>,
) -> ApiResult<axum::Json<RemoteFileList>> {
    let session = stored(&remote, id).await?;
    authorize_in(
        &current,
        Action::RemoteSessionRead,
        session.company_id,
        no_such_session,
    )?;
    let limit = FILES_PER_PAGE as i64 + 1;
    let mut found =
        db::remote_sessions::files(&remote.pool, session.id, event, query.after, limit).await?;
    let more = found.len() > FILES_PER_PAGE;
    found.truncate(FILES_PER_PAGE);
    let next = found.last().filter(|_| more).map(|f| f.id);
    let hex = |hash: Vec<u8>| hash.iter().map(|b| format!("{b:02x}")).collect();
    let items = found.into_iter().map(|f| RemoteFile {
        at: f.at,
        path: f.path,
        size: f.size,
        sha256: f.sha256.map(hex).unwrap_or_default(),
    });
    Ok(axum::Json(RemoteFileList {
        items: items.collect(),
        next,
    }))
}

/// End a remote desktop session, one's own or somebody else's.
#[utoipa::path(
    delete,
    path = "/remote/sessions/{id}",
    tag = "remote",
    operation_id = "endRemoteSession",
    params(("id" = Uuid, Path, description = "Remote session id")),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = NO_CONTENT, description = "It ends, or had ended"),
        (status = FORBIDDEN, description = "Needs remote.connect",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such session",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn end(
    State(remote): State<Remote>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    let session = stored(&remote, id).await?;
    authorize_in(
        &current,
        Action::RemoteConnect,
        session.company_id,
        no_such_session,
    )?;
    if session.ended_at.is_some() {
        return Ok(StatusCode::NO_CONTENT);
    }
    let user = current.user();
    let entry = audit(
        Some(user.id),
        session.company_id,
        ip,
        "remote.end",
        session.device_id,
        json!({ "session": id }),
    );
    db::audit::record(&remote.pool, &entry).await?;
    let by = format!("ended by {} {}", user.first_name, user.last_name);
    remote
        .sessions
        .end_where(by.trim(), |i, _| *i == session.id);
    Ok(StatusCode::NO_CONTENT)
}

/// The WebSocket of a viewer. Binary messages, as in
/// `src/protocol/wire/proto/remote.proto`: the ticket first.
#[utoipa::path(
    get,
    path = "/remote/viewer",
    tag = "remote",
    operation_id = "connectViewer",
    responses(
        (status = SWITCHING_PROTOCOLS, description = "Connected; the viewer speaks first"),
        (status = BAD_REQUEST, description = "Not a WebSocket request",
            body = Problem, content_type = "application/problem+json"),
        (status = TOO_MANY_REQUESTS, description = "Too many tickets that were not good",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn connect_viewer(
    State(remote): State<Remote>,
    ClientIp(ip): ClientIp,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> ApiResult<Response> {
    remote.guesses.check(ip).map_err(ApiError::rate_limited)?;
    let upgrade = upgrade.map_err(|e| ApiError::bad_request(e.body_text()))?;
    Ok(upgrade
        .max_message_size(MAX_FRAME_BYTES)
        .max_frame_size(MAX_FRAME_BYTES)
        .on_upgrade(move |socket| async move { remote.viewer(socket, ip).await }))
}

/// The next thing a side says to the server; `None` once it is lost, or says
/// something else.
pub async fn next_relay(socket: &mut WebSocket) -> Option<relay::Body> {
    loop {
        match socket.recv().await?.ok()? {
            Message::Binary(frame) => match Frame::read(frame) {
                Ok(Some(Frame::Relay(relay::Body::Ping(_)))) => {}
                Ok(Some(Frame::Relay(body))) => return Some(body),
                _ => return None,
            },
            Message::Ping(_) | Message::Pong(_) => {}
            _ => return None,
        }
    }
}

pub fn frame(message: impl Into<Relay>) -> Message {
    Message::Binary(message.into().to_frame())
}

/// Says why, and closes once that was read.
async fn turn_away(mut socket: WebSocket, reason: &str) {
    let _ = timeout(Duration::from_secs(5), async {
        let ended = Ended {
            reason: reason.to_owned(),
            by_person: false,
        };
        if socket.send(frame(ended)).await.is_ok()
            && socket.send(Message::Close(None)).await.is_ok()
        {
            while let Some(Ok(_)) = socket.recv().await {}
        }
    })
    .await;
}

impl Remote {
    async fn viewer(self, mut socket: WebSocket, ip: Option<IpAddr>) {
        let hello = loop {
            // It may be a person who decides about an update.
            let limit = if self.files.version().is_some() {
                self.limits.ticket
            } else {
                HANDSHAKE_LIMIT
            };
            let Ok(Some(relay::Body::ViewerHello(hello))) =
                timeout(limit, next_relay(&mut socket)).await
            else {
                return;
            };
            let newer = viewers::newer(&self.files, &hello.version, &hello.system);
            match newer.filter(|_| !hello.not_now && matches!(hello.who, Some(Who::Ticket(_)))) {
                Some(version) => {
                    if socket.send(frame(UpdateFirst { version })).await.is_err() {
                        return;
                    }
                }
                None => break hello,
            }
        };
        let ViewerHello { who, key, .. } = hello;
        let admitted = match who {
            Some(Who::Ticket(ticket)) => match self.sessions.redeem(&ticket, self.limits.ticket) {
                Ok(id) => Ok(id),
                Err(bad) => {
                    let why = match &bad {
                        BadTicket::Unknown => "it is not one of this server's",
                        BadTicket::Known(why, _) => why,
                    };
                    self.guesses.failed(ip);
                    self.ticket_refused(ip, why, &bad).await;
                    Err(format!(
                        "This link cannot be used: {why}. Start the session again in Outpost."
                    ))
                }
            },
            Some(Who::Resume(r)) => {
                let hash = signing::sha256(&r.secret);
                let id = r.session_id.parse::<RemoteSessionId>().ok().filter(|id| {
                    let open = self.sessions.open();
                    open.get(id).is_some_and(|o| o.secret == Some(hash))
                });
                id.ok_or_else(|| {
                    self.guesses.failed(ip);
                    "The session has ended.".to_owned()
                })
            }
            None => Err("The viewer did not say what it wants.".to_owned()),
        };
        match admitted {
            Err(reason) => turn_away(socket, &reason).await,
            Ok(id) => {
                let arrived = Event::Viewer(Box::new(Arrived { socket, key, ip }));
                let sent = match self.sessions.open().get(&id) {
                    Some(open) => open.events.send(arrived).map_err(|e| e.0),
                    None => Err(arrived),
                };
                if let Err(Event::Viewer(back)) = sent {
                    turn_away(back.socket, "The session has ended.").await;
                }
            }
        }
    }
}

/// The WebSocket `outpost-remote-agent` opens for a session it was asked for.
#[utoipa::path(
    get,
    path = "/remote/agent/session",
    tag = "remote",
    operation_id = "connectRemoteAgentSession",
    responses(
        (status = SWITCHING_PROTOCOLS, description = "Connected; the server speaks first"),
        (status = BAD_REQUEST, description = "Not a WebSocket request",
            body = Problem, content_type = "application/problem+json"),
        (status = TOO_MANY_REQUESTS, description = "Too many failed attempts",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn connect_device(
    State(remote): State<Remote>,
    ClientIp(ip): ClientIp,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> ApiResult<Response> {
    let sessions = remote.sessions.clone();
    remote.agents.accept_one(
        Role::RemoteSession,
        upgrade,
        ip,
        move |device, mut socket| async move {
            // Which one it is for: with the order it was given. It may come
            // again with it while the session lasts.
            let ticket = loop {
                match timeout(HANDSHAKE_LIMIT, socket.recv()).await {
                    Ok(Some(Ok(Message::Binary(frame)))) => {
                        match AgentMessage::from_frame(&frame) {
                            Ok(Some(agent_message::Body::RemoteTicket(ticket))) => break ticket,
                            _ => return,
                        }
                    }
                    Ok(Some(Ok(Message::Ping(_) | Message::Pong(_)))) => {}
                    _ => return,
                }
            };
            let Ok(id) = ticket.session_id.parse::<RemoteSessionId>() else {
                return;
            };
            let events = sessions
                .open()
                .get(&id)
                .filter(|o| o.device == device && o.signature.as_ref() == Some(&ticket.signature))
                .map(|o| o.events.clone());
            match events {
                Some(events) => {
                    let _ = events.send(Event::Device(Box::new(socket)));
                }
                None => turn_away(socket, "the session has ended").await,
            }
        },
    )
}
