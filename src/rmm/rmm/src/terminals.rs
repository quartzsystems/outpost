// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Terminals: a browser on one side, a shell on a device on the other, and
//! this in between.
//!
//! Every terminal is a task of its own with a connection to each side. What
//! is typed goes through at once. What is shown does, too, but only a window
//! of it is ever on its way: the browser says how much it has drawn, and
//! beyond the window nothing more is read from the device, which then stops
//! reading from the shell.

use std::{
    collections::{HashMap, VecDeque},
    net::IpAddr,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use authz::{Action, Resource};
use axum::{
    extract::{
        State, WebSocketUpgrade,
        ws::{Message, WebSocket, rejection::WebSocketUpgradeRejection},
    },
    http::StatusCode,
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_util::{
    SinkExt, StreamExt,
    stream::{SplitSink, SplitStream},
};
use http::{
    ApiError, ApiResult, ClientIp, CurrentSession, Problem,
    extract::{Json, Path, Query},
};
use model::{AgentKind, CompanyId, DeviceId, OffsetDateTime, OsFamily, TerminalSessionId, UserId};
use serde::{Deserialize, Serialize};
use serde_json::json;
use signing::{Command, Purpose, Role};
use tokio::{
    sync::{mpsc, watch},
    time::{Instant, MissedTickBehavior, interval, sleep_until, timeout},
};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;
use wire::{
    AgentMessage, COMMAND_GOOD_FOR, Heartbeat, Message as _, OpenTerminal, SILENCE_LIMIT,
    ServerMessage, TerminalData, TerminalEnd, TerminalRequest, TerminalSize, TerminalTicket,
    agent_message, terminal_request,
};

use crate::{
    Rmm,
    devices::{authorize_in, no_such_device, readable},
    jobs::StartedBy,
};

/// Terminals on one device at once.
const MOST: usize = 4;
/// How long an address for a browser is good, once.
const ADDRESS_GOOD_FOR: Duration = Duration::from_secs(30);
/// How long a device has to answer.
const ANSWER_LIMIT: Duration = Duration::from_secs(20);
/// How long a shell is kept for a browser that is gone.
const KEPT_FOR: Duration = Duration::from_secs(30);
const IDLE_LIMIT: Duration = Duration::from_secs(30 * 60);
/// Between looks at whether both sides are there and still may.
const LOOK_EVERY: Duration = Duration::from_secs(10);
/// A browser answers every look.
const BROWSER_SILENCE: Duration = Duration::from_secs(35);
/// What may be shown and not drawn yet.
const WINDOW: u64 = 256 << 10;
/// What is kept for a page that is loaded again.
const KEPT: u64 = 64 << 10;
/// What may be typed and not taken by the device yet. Browsers hold back
/// long before.
const TYPED_AHEAD: u64 = 1 << 20;
/// The largest message of a browser.
const MAX_FRAME: usize = 128 << 10;
const GOODBYE: Duration = Duration::from_secs(2);
/// A terminal that ended before its browser was there, as when the device
/// refuses it, waits this long to tell it why.
const LATE_BROWSER: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TerminalShell {
    /// Windows only, as is the next.
    Powershell,
    CommandPrompt,
    /// The system account's own, on macOS and Linux.
    LoginShell,
}

impl TerminalShell {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Powershell => "powershell",
            Self::CommandPrompt => "command_prompt",
            Self::LoginShell => "login_shell",
        }
    }

    const fn wire(self) -> terminal_request::Shell {
        match self {
            Self::Powershell => terminal_request::Shell::Powershell,
            Self::CommandPrompt => terminal_request::Shell::CommandPrompt,
            Self::LoginShell => terminal_request::Shell::Login,
        }
    }

    fn for_system(wanted: Option<Self>, family: OsFamily) -> ApiResult<Self> {
        let windows = family == OsFamily::Windows;
        match wanted {
            None if windows => Ok(Self::Powershell),
            None => Ok(Self::LoginShell),
            Some(shell) if (shell == Self::LoginShell) != windows => Ok(shell),
            Some(_) => Err(ApiError::validation("shell: this device does not have it")),
        }
    }
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewTerminal {
    /// PowerShell on Windows and the login shell elsewhere if left out.
    #[serde(default)]
    pub shell: Option<TerminalShell>,
    /// The size to begin with.
    #[schema(minimum = 2, maximum = 1000)]
    pub columns: u32,
    #[schema(minimum = 1, maximum = 1000)]
    pub rows: u32,
}

/// Where a browser connects to a terminal.
///
/// Binary messages are what is typed and shown. Text messages are JSON. The
/// server sends `{"type":"attached","position":n}` first, where in all that
/// was shown the next byte is; `{"type":"typed","bytes":n}`, how much of what
/// was typed on this connection the device has taken; and
/// `{"type":"ended","reason":"..."}` last. The browser sends
/// `{"type":"drawn","position":n}`, up to where it has drawn;
/// `{"type":"size","columns":n,"rows":n}`; and `{"type":"end"}`.
#[derive(Debug, Serialize, ToSchema)]
pub struct TerminalAddress {
    pub id: Uuid,
    /// A path for one WebSocket, within 30 seconds. With `position` it goes
    /// on from there, if that is still kept.
    pub address: String,
    pub shell: TerminalShell,
}

/// Who had a terminal, and how it ended.
#[derive(Debug, Serialize, ToSchema)]
pub struct TerminalSessionView {
    pub id: Uuid,
    pub user: StartedBy,
    #[schema(required = true)]
    pub ip: Option<String>,
    pub shell: String,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub started_at: Option<OffsetDateTime>,
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub ended_at: Option<OffsetDateTime>,
    #[schema(required = true)]
    pub end_reason: Option<String>,
    pub bytes_typed: i64,
    pub bytes_shown: i64,
}

impl From<db::terminals::Session> for TerminalSessionView {
    fn from(s: db::terminals::Session) -> Self {
        Self {
            id: s.id.as_uuid(),
            user: StartedBy {
                id: s.user_id.as_uuid(),
                name: s.user_name,
            },
            ip: s.ip,
            shell: s.shell,
            created_at: s.created_at,
            started_at: s.started_at,
            ended_at: s.ended_at,
            end_reason: s.end_reason,
            bytes_typed: s.bytes_typed,
            bytes_shown: s.bytes_shown,
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TerminalSessionList {
    pub items: Vec<TerminalSessionView>,
}

/// What reaches a terminal's task.
enum Event {
    Device(Box<WebSocket>),
    Browser(Box<Attached>),
    End(String),
}

struct Attached {
    socket: WebSocket,
    /// Whose it is now: they may have signed in again.
    current: CurrentSession,
    position: Option<u64>,
}

struct Open {
    device: DeviceId,
    company: CompanyId,
    user: UserId,
    shell: TerminalShell,
    /// What the device has to show.
    signature: Vec<u8>,
    /// The secret in the latest address, and until when it is good.
    address: Option<(String, Instant)>,
    events: mpsc::UnboundedSender<Event>,
    /// It only stays to tell a browser that comes too late.
    is_over: bool,
}

/// Every open terminal.
#[derive(Clone, Default)]
pub struct Terminals(Arc<Mutex<HashMap<TerminalSessionId, Open>>>);

impl Terminals {
    fn open(&self) -> MutexGuard<'_, HashMap<TerminalSessionId, Open>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn end_where(&self, reason: &str, which: impl Fn(&TerminalSessionId, &Open) -> bool) {
        for (_, open) in self.open().iter().filter(|(id, o)| which(id, o)) {
            let _ = open.events.send(Event::End(reason.to_owned()));
        }
    }

    /// Ends a device's terminals.
    pub fn end_of_device(&self, device: DeviceId, reason: &str) {
        self.end_where(reason, |_, o| o.device == device);
    }

    /// A device does not do what it was asked.
    pub fn refused(&self, device: DeviceId, id: TerminalSessionId, reason: &str) {
        let reason = format!("the device refused it: {reason}");
        self.end_where(&reason, |i, o| *i == id && o.device == device);
    }

    /// A new address for a terminal of this user.
    fn address(&self, id: TerminalSessionId, user: UserId) -> ApiResult<TerminalAddress> {
        let mut secret = [0u8; 32];
        getrandom::fill(&mut secret).map_err(|e| ApiError::internal(e.to_string()))?;
        let secret = URL_SAFE_NO_PAD.encode(secret);
        let mut open = self.open();
        let open = open
            .get_mut(&id)
            .filter(|o| o.user == user)
            .ok_or_else(no_such_terminal)?;
        open.address = Some((secret.clone(), Instant::now() + ADDRESS_GOOD_FOR));
        Ok(TerminalAddress {
            id: id.as_uuid(),
            address: format!("/api/v1/rmm/terminal-sessions/{id}/connect?ticket={secret}"),
            shell: open.shell,
        })
    }

    /// Takes an address, which is then used up.
    fn redeem(
        &self,
        id: TerminalSessionId,
        user: UserId,
        secret: &str,
    ) -> Option<mpsc::UnboundedSender<Event>> {
        let mut open = self.open();
        let open = open.get_mut(&id).filter(|o| o.user == user)?;
        let (expected, until) = open.address.as_ref()?;
        // Hashed first: how long this takes says nothing about the secret.
        let same = signing::sha256(expected.as_bytes()) == signing::sha256(secret.as_bytes());
        if !same || Instant::now() > *until {
            return None;
        }
        open.address = None;
        Some(open.events.clone())
    }
}

fn no_such_terminal() -> ApiError {
    ApiError::not_found("No such terminal, or it has ended.")
}

/// Open a terminal on a device that is online: a shell of its system
/// account.
#[utoipa::path(
    post,
    path = "/rmm/devices/{id}/terminal",
    tag = "rmm",
    operation_id = "openTerminal",
    params(("id" = String, Path, description = "Device id or short id")),
    request_body = NewTerminal,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = CREATED, description = "Where to connect", body = TerminalAddress),
        (status = FORBIDDEN, description = "Needs terminal.connect",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such device",
            body = Problem, content_type = "application/problem+json"),
        (status = CONFLICT,
            description = "It is offline (`offline`), its policy has Terminal off \
                (`terminal_off`), or four are open on it (`too_many`)",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid input",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn create(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<String>,
    Json(body): Json<NewTerminal>,
) -> ApiResult<Response> {
    if !(2..=1000).contains(&body.columns) || !(1..=1000).contains(&body.rows) {
        return Err(ApiError::validation("columns, rows: must be at most 1000"));
    }
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let device = readable(&mut tx, &current, &id).await?;
    authorize_in(
        &current,
        Action::TerminalOpen,
        device.company_id,
        no_such_device,
    )?;
    let shell = TerminalShell::for_system(body.shell, device.facts.os_family)?;
    if let Some(policy) = turned_off(&mut tx, device.id).await? {
        return Err(ApiError::conflict(
            "terminal_off",
            format!("The policy {policy} has Terminal off."),
        ));
    }
    let Some(expires_at) = rmm
        .agents
        .until(device.id, AgentKind::Rmm, COMMAND_GOOD_FOR)
    else {
        return Err(ApiError::conflict("offline", "The device is offline."));
    };

    let id = TerminalSessionId::new();
    let request = TerminalRequest {
        shell: shell.wire().into(),
        columns: body.columns,
        rows: body.rows,
    }
    .encode_to_vec();
    let signature = rmm.command_keys.sign(&Command {
        purpose: Purpose::Terminal,
        device_id: &device.id.to_string(),
        id: &id.to_string(),
        expires_at,
        content: &request,
    });
    let (events, inbox) = mpsc::unbounded_channel();
    {
        let mut open = rmm.terminals.open();
        if open
            .values()
            .filter(|o| o.device == device.id && !o.is_over)
            .count()
            >= MOST
        {
            return Err(ApiError::conflict(
                "too_many",
                format!("{MOST} terminals are open on this device already."),
            ));
        }
        open.insert(
            id,
            Open {
                device: device.id,
                company: device.company_id,
                user: current.user().id,
                shell,
                signature: signature.clone(),
                address: None,
                events,
                is_over: false,
            },
        );
    }
    // From here on the task takes it off the list, whatever happens.
    let user = current.user().id;
    let mut session = Session::new(rmm.clone(), id, device.id, device.company_id, current);
    let stored = async {
        db::terminals::create(
            &mut *tx,
            id,
            device.id,
            device.company_id,
            user,
            ip,
            shell.as_str(),
        )
        .await?;
        let detail =
            json!({ "terminal": id, "shell": shell.as_str(), "name": device.facts.host_name });
        db::audit::record(
            &mut *tx,
            &audit(
                user,
                device.company_id,
                ip,
                "terminal.open",
                device.id,
                detail,
            ),
        )
        .await?;
        tx.commit().await.map_err(db::Error::from)
    };
    if let Err(e) = stored.await {
        session.is_stored = false;
        return Err(e.into());
    }
    let address = rmm.terminals.address(id, user)?;
    tokio::spawn(session.run(inbox));
    let ticket = TerminalTicket {
        session_id: id.to_string(),
        expires_at,
        signature,
        request,
    };
    rmm.agents.say(
        device.id,
        AgentKind::Rmm,
        OpenTerminal {
            ticket: Some(ticket),
        },
    );
    Ok((StatusCode::CREATED, axum::Json(address)).into_response())
}

fn audit<'a>(
    user: UserId,
    company: CompanyId,
    ip: Option<IpAddr>,
    action: &'a str,
    device: DeviceId,
    detail: serde_json::Value,
) -> db::audit::Entry<'a> {
    db::audit::Entry {
        actor_id: Some(user),
        company_id: Some(company),
        action,
        resource_type: "device",
        resource_id: Some(device.as_uuid()),
        ip,
        detail,
    }
}

/// The name of the device's policy if that has terminals off.
async fn turned_off(
    conn: &mut db::PgConnection,
    device: DeviceId,
) -> Result<Option<String>, db::Error> {
    let (_, policies) = db::policies::effective(conn, &[device]).await?;
    Ok(policies
        .into_iter()
        .find(|p| p.content.endpoint().is_some_and(|s| !s.terminal))
        .map(|p| p.name))
}

/// Get another address for one's own terminal, whose connection was lost.
#[utoipa::path(
    post,
    path = "/rmm/terminal-sessions/{id}/attach",
    tag = "rmm",
    operation_id = "attachTerminal",
    params(("id" = Uuid, Path, description = "Terminal session id")),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "Where to connect", body = TerminalAddress),
        (status = NOT_FOUND, description = "No such terminal of yours, or it has ended",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn attach(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Path(id): Path<Uuid>,
) -> ApiResult<axum::Json<TerminalAddress>> {
    let id = TerminalSessionId::from_uuid(id);
    let company = rmm.terminals.open().get(&id).map(|o| o.company);
    let company = company.ok_or_else(no_such_terminal)?;
    authorize_in(&current, Action::TerminalOpen, company, no_such_terminal)?;
    Ok(axum::Json(rmm.terminals.address(id, current.user().id)?))
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ConnectParams {
    pub ticket: String,
    /// How much of what was shown this page has. Without it, it gets the
    /// latest there is.
    pub position: Option<u64>,
}

/// The WebSocket of a browser, at an address from `openTerminal` or
/// `attachTerminal`.
#[utoipa::path(
    get,
    path = "/rmm/terminal-sessions/{id}/connect",
    tag = "rmm",
    operation_id = "connectTerminal",
    params(("id" = Uuid, Path, description = "Terminal session id"), ConnectParams),
    security(("session" = [])),
    responses(
        (status = SWITCHING_PROTOCOLS, description = "Connected"),
        (status = BAD_REQUEST, description = "Not a WebSocket request",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "The address was used, or is too old",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn connect(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Path(id): Path<Uuid>,
    Query(params): Query<ConnectParams>,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> ApiResult<Response> {
    let id = TerminalSessionId::from_uuid(id);
    let company = rmm.terminals.open().get(&id).map(|o| o.company);
    let company = company.ok_or_else(no_such_terminal)?;
    authorize_in(&current, Action::TerminalOpen, company, no_such_terminal)?;
    let upgrade = upgrade.map_err(|e| ApiError::bad_request(e.body_text()))?;
    let events = rmm
        .terminals
        .redeem(id, current.user().id, &params.ticket)
        .ok_or_else(no_such_terminal)?;
    Ok(upgrade
        .max_message_size(MAX_FRAME)
        .max_frame_size(MAX_FRAME)
        .on_upgrade(move |socket| async move {
            let _ = events.send(Event::Browser(Box::new(Attached {
                socket,
                current,
                position: params.position,
            })));
        }))
}

/// List who had a terminal on a device, the latest 200, newest first.
#[utoipa::path(
    get,
    path = "/rmm/devices/{id}/terminal-sessions",
    tag = "rmm",
    operation_id = "listTerminalSessions",
    params(("id" = String, Path, description = "Device id or short id")),
    security(("session" = [])),
    responses(
        (status = OK, description = "The sessions", body = TerminalSessionList),
        (status = NOT_FOUND, description = "No such device",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn list(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<axum::Json<TerminalSessionList>> {
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let device = readable(&mut conn, &current, &id).await?;
    authorize_in(
        &current,
        Action::TerminalRead,
        device.company_id,
        no_such_device,
    )?;
    let only = current.companies();
    let sessions = db::terminals::of_device(&mut *conn, device.id, only.as_deref()).await?;
    Ok(axum::Json(TerminalSessionList {
        items: sessions.into_iter().map(Into::into).collect(),
    }))
}

/// End a terminal, one's own or somebody else's.
#[utoipa::path(
    delete,
    path = "/rmm/terminal-sessions/{id}",
    tag = "rmm",
    operation_id = "endTerminal",
    params(("id" = Uuid, Path, description = "Terminal session id")),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = NO_CONTENT, description = "It ends"),
        (status = FORBIDDEN, description = "Needs terminal.connect",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such terminal, or it has ended",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn end(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    let id = TerminalSessionId::from_uuid(id);
    let open = rmm.terminals.open().get(&id).map(|o| (o.device, o.company));
    let (device, company) = open.ok_or_else(no_such_terminal)?;
    authorize_in(&current, Action::TerminalOpen, company, no_such_terminal)?;
    let user = current.user();
    let entry = audit(
        user.id,
        company,
        ip,
        "terminal.end",
        device,
        json!({ "terminal": id }),
    );
    db::audit::record(&rmm.pool, &entry).await?;
    let by = format!("ended by {} {}", user.first_name, user.last_name);
    rmm.terminals.end_where(by.trim(), |i, _| *i == id);
    Ok(StatusCode::NO_CONTENT)
}

/// The WebSocket `outpost-agent` opens for a terminal it was asked for.
#[utoipa::path(
    get,
    path = "/rmm/agent/terminal",
    tag = "rmm",
    operation_id = "connectAgentTerminal",
    responses(
        (status = SWITCHING_PROTOCOLS, description = "Connected; the server speaks first"),
        (status = BAD_REQUEST, description = "Not a WebSocket request",
            body = Problem, content_type = "application/problem+json"),
        (status = TOO_MANY_REQUESTS, description = "Too many failed attempts",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn connect_device(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> ApiResult<Response> {
    let terminals = rmm.terminals.clone();
    rmm.agents.accept_one(
        Role::Terminal,
        upgrade,
        ip,
        move |device, mut socket| async move {
            // Which one it is for: with the ticket it was given.
            let ticket = loop {
                match socket.recv().await {
                    Some(Ok(Message::Binary(frame))) => match AgentMessage::from_frame(&frame) {
                        Ok(Some(agent_message::Body::TerminalTicket(ticket))) => break ticket,
                        _ => return,
                    },
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                    _ => return,
                }
            };
            let Ok(id) = ticket.session_id.parse::<TerminalSessionId>() else {
                return;
            };
            let mut open = terminals.open();
            if let Some(open) = open
                .get_mut(&id)
                .filter(|o| o.device == device && o.signature == ticket.signature)
            {
                // For one connection only.
                open.signature = vec![0];
                let _ = open.events.send(Event::Device(Box::new(socket)));
            }
        },
    )
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ToBrowser<'a> {
    Attached { position: u64 },
    Typed { bytes: u64 },
    Ended { reason: &'a str },
}

impl ToBrowser<'_> {
    fn message(&self) -> Out {
        let text = serde_json::to_string(self).unwrap_or_default();
        (Message::Text(text.into()), 0)
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum FromBrowser {
    Drawn { position: u64 },
    Size { columns: u32, rows: u32 },
    End,
}

type Out = (Message, u64);

/// One side's connection, whose messages are written by a task of its own.
struct Side {
    from: SplitStream<WebSocket>,
    to: mpsc::UnboundedSender<Out>,
    heard: Instant,
}

impl Side {
    /// Beside each message is how much of it was typed; `taken` counts that
    /// once it is on its way.
    fn new(
        socket: WebSocket,
        mut messages: mpsc::UnboundedReceiver<Out>,
        to: mpsc::UnboundedSender<Out>,
        taken: watch::Sender<u64>,
    ) -> Self {
        let (mut sink, from) = socket.split();
        tokio::spawn(async move {
            while let Some((message, bytes)) = messages.recv().await {
                if sink.send(message).await.is_err() {
                    return;
                }
                if bytes > 0 {
                    taken.send_modify(|t| *t += bytes);
                }
            }
            let _: Result<_, _> = timeout(GOODBYE, close(&mut sink)).await;
        });
        Self {
            from,
            to,
            heard: Instant::now(),
        }
    }
}

impl Side {
    /// Says nothing more, and hears the other side out: closing with
    /// something unread would take back what was said last.
    fn finish(self) {
        let Self { mut from, to, .. } = self;
        drop(to);
        tokio::spawn(timeout(GOODBYE, async move {
            while let Some(Ok(_)) = from.next().await {}
        }));
    }
}

async fn close(sink: &mut SplitSink<WebSocket, Message>) {
    let _ = sink.close().await;
}

/// Tells the browser that comes too late why there is no terminal.
async fn tell_late(inbox: &mut mpsc::UnboundedReceiver<Event>, reason: &str) {
    while let Some(event) = inbox.recv().await {
        if let Event::Browser(b) = event {
            let (to, messages) = mpsc::unbounded_channel();
            let _ = to.send(ToBrowser::Ended { reason }.message());
            Side::new(b.socket, messages, to, watch::Sender::new(0)).finish();
            return;
        }
    }
}

/// A terminal while it is open.
struct Session {
    rmm: Rmm,
    id: TerminalSessionId,
    device: DeviceId,
    company: CompanyId,
    current: CurrentSession,
    is_stored: bool,
    /// Whether a browser was ever there.
    was_seen: bool,
    /// What was shown and is kept, the first of it at `start`.
    shown: VecDeque<u8>,
    start: u64,
    /// Up to where it was sent to the browser, and drawn there.
    sent: u64,
    drawn: u64,
    /// How much was typed, in all.
    typed: u64,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.rmm.terminals.open().remove(&self.id);
    }
}

fn frame(message: impl Into<ServerMessage>) -> Out {
    (Message::Binary(message.into().to_frame().into()), 0)
}

impl Session {
    fn new(
        rmm: Rmm,
        id: TerminalSessionId,
        device: DeviceId,
        company: CompanyId,
        current: CurrentSession,
    ) -> Self {
        Self {
            rmm,
            id,
            device,
            company,
            current,
            is_stored: true,
            was_seen: false,
            shown: VecDeque::new(),
            start: 0,
            sent: 0,
            drawn: 0,
            typed: 0,
        }
    }

    fn end(&self) -> u64 {
        self.start + self.shown.len() as u64
    }

    async fn run(mut self, mut inbox: mpsc::UnboundedReceiver<Event>) {
        let reason = self.converse(&mut inbox).await;
        tracing::info!(id = %self.id, device = %self.device, reason, "a terminal ended");
        let (typed, shown) = (self.typed.cast_signed(), self.end().cast_signed());
        if self.is_stored
            && let Err(e) =
                db::terminals::ended(&self.rmm.pool, self.id, &reason, typed, shown).await
        {
            tracing::error!(error = %e, "noting that a terminal ended failed");
        }
        if !self.was_seen {
            let _ = timeout(LATE_BROWSER, tell_late(&mut inbox, &reason)).await;
        }
    }

    /// Carries bytes both ways until it is over; why it is.
    async fn converse(&mut self, inbox: &mut mpsc::UnboundedReceiver<Event>) -> String {
        let agents = self.rmm.agents.clone();
        let created = Instant::now();
        let mut device: Option<Side> = None;
        let mut browser: Option<Side> = None;
        // What is typed before the device is there waits for it.
        let (to_device, for_device) = mpsc::unbounded_channel();
        let mut for_device = Some(for_device);
        let (counter, mut taken) = watch::channel(0u64);
        let mut typed_before = 0;
        let mut gone_since = Instant::now();
        let mut typed_at = Instant::now();
        let mut used = false;
        let mut look = interval(LOOK_EVERY);
        look.set_missed_tick_behavior(MissedTickBehavior::Delay);

        let reason = loop {
            let may_read = self.end() - self.drawn < WINDOW;
            if !may_read && let Some(d) = &mut device {
                // It cannot be heard.
                d.heard = Instant::now();
            }
            let silent = device.as_ref().map(|d| d.heard + SILENCE_LIMIT);
            tokio::select! {
                event = inbox.recv() => match event {
                    Some(Event::Device(socket)) => {
                        if let Some(messages) = for_device.take() {
                            device = Some(Side::new(
                                *socket,
                                messages,
                                to_device.clone(),
                                counter.clone(),
                            ));
                            if let Err(e) = db::terminals::started(&self.rmm.pool, self.id).await {
                                tracing::error!(error = %e, "noting that a terminal opened failed");
                            }
                        }
                    }
                    Some(Event::Browser(b)) => {
                        let (to, messages) = mpsc::unbounded_channel();
                        let Attached { socket, current, position } = *b;
                        self.current = current;
                        self.attached(&to, position);
                        typed_before = self.typed;
                        // The one before is closed by being dropped.
                        browser = Some(Side::new(socket, messages, to, watch::Sender::new(0)));
                    }
                    Some(Event::End(reason)) => break reason,
                    None => break "it was given up".to_owned(),
                },
                message = next(&mut device), if may_read => match message {
                    Some(Message::Binary(frame)) => {
                        if let Some(d) = &mut device {
                            d.heard = Instant::now();
                        }
                        match AgentMessage::from_frame(&frame) {
                            Ok(Some(agent_message::Body::TerminalData(d))) => {
                                self.show(&d.data, browser.as_ref());
                            }
                            Ok(Some(agent_message::Body::TerminalEnd(e))) => {
                                break if e.reason.is_empty() {
                                    "the shell ended".to_owned()
                                } else {
                                    crate::metrics::clean_to(&e.reason, 300)
                                };
                            }
                            Ok(_) => {}
                            Err(_) => break "the device said something odd".to_owned(),
                        }
                    }
                    Some(Message::Close(_)) | None => {
                        break "the connection to the device was lost".to_owned();
                    }
                    Some(_) => {}
                },
                message = next(&mut browser) => {
                    if let Some(b) = &mut browser {
                        b.heard = Instant::now();
                    }
                    match message {
                        Some(Message::Binary(data)) if !data.is_empty() => {
                            typed_at = Instant::now();
                            used = true;
                            let bytes = data.len() as u64;
                            self.typed += bytes;
                            if self.typed - *taken.borrow() > TYPED_AHEAD {
                                break "more was typed than the device takes".to_owned();
                            }
                            let data = data.into();
                            let _ = to_device.send((frame(TerminalData { data }).0, bytes));
                        }
                        Some(Message::Text(text)) => match serde_json::from_str(&text) {
                            Ok(FromBrowser::Drawn { position }) => {
                                self.drawn = position.clamp(self.drawn, self.sent);
                                self.trim();
                            }
                            Ok(FromBrowser::Size { columns, rows }) => {
                                let _ = to_device.send(frame(TerminalSize {
                                    columns: columns.clamp(2, 1000),
                                    rows: rows.clamp(1, 1000),
                                }));
                            }
                            Ok(FromBrowser::End) => break "disconnected".to_owned(),
                            Err(_) => {}
                        },
                        Some(Message::Close(_)) | None => {
                            browser = None;
                            gone_since = Instant::now();
                        }
                        Some(_) => {}
                    }
                }
                Ok(()) = taken.changed() => {
                    let bytes = taken.borrow_and_update().saturating_sub(typed_before);
                    if let Some(b) = &browser {
                        let _ = b.to.send(ToBrowser::Typed { bytes }.message());
                    }
                }
                _ = look.tick() => {
                    if device.is_some() {
                        let _ = to_device.send(frame(Heartbeat {}));
                    }
                    if let Some(b) = &browser {
                        let _ = b.to.send((Message::Ping(Vec::new().into()), 0));
                        if b.heard.elapsed() > BROWSER_SILENCE {
                            browser = None;
                            gone_since = Instant::now();
                        }
                    }
                    if let Some(reason) = self.look_again(std::mem::take(&mut used)).await {
                        break reason;
                    }
                }
                () = sleep_until(created + ANSWER_LIMIT), if device.is_none() => {
                    break "the device did not answer".to_owned();
                }
                () = sleep_until(gone_since + KEPT_FOR), if browser.is_none() => {
                    break "the browser was gone".to_owned();
                }
                () = sleep_until(typed_at + IDLE_LIMIT) => {
                    break "30 minutes without input".to_owned();
                }
                () = sleep_until(silent.unwrap_or(created)), if silent.is_some() && may_read => {
                    break "the connection to the device was lost".to_owned();
                }
                () = agents.closing() => break "the server stopped".to_owned(),
            }
        };
        // Before the browser hears of it: it may open another one at once.
        if let Some(open) = self.rmm.terminals.open().get_mut(&self.id) {
            open.is_over = true;
        }
        let _ = to_device.send(frame(TerminalEnd {
            reason: String::new(),
        }));
        if let Some(b) = browser {
            let _ = b.to.send(ToBrowser::Ended { reason: &reason }.message());
            b.finish();
        }
        if let Some(d) = device {
            d.finish();
        }
        reason
    }

    /// A browser is here: it gets what it does not have yet.
    fn attached(&mut self, to: &mpsc::UnboundedSender<Out>, position: Option<u64>) {
        self.was_seen = true;
        let end = self.end();
        let from = position.map_or(self.start, |p| p.clamp(self.start, end));
        (self.sent, self.drawn) = (from, from);
        let _ = to.send(ToBrowser::Attached { position: from }.message());
        self.send_rest(to);
    }

    fn send_rest(&mut self, to: &mpsc::UnboundedSender<Out>) {
        let from = usize::try_from(self.sent - self.start).unwrap_or(usize::MAX);
        let rest: Vec<u8> = self.shown.range(from..).copied().collect();
        if !rest.is_empty() {
            let _ = to.send((Message::Binary(rest.into()), 0));
        }
        self.sent = self.end();
    }

    fn show(&mut self, data: &[u8], browser: Option<&Side>) {
        self.shown.extend(data);
        if let Some(b) = browser {
            self.send_rest(&b.to);
        }
        self.trim();
    }

    /// Forgets what was drawn, but for the latest.
    fn trim(&mut self) {
        let keep_from = self.end().saturating_sub(KEPT).min(self.drawn);
        let gone = usize::try_from(keep_from.saturating_sub(self.start)).unwrap_or(0);
        self.shown.drain(..gone);
        self.start += gone as u64;
    }

    /// Whether the user still may; why not. A failure of the database changes
    /// nothing.
    async fn look_again(&mut self, used: bool) -> Option<String> {
        let looked = async {
            let mut conn = self.rmm.pool.acquire().await?;
            let Some(session) = db::sessions::recheck(&mut conn, self.current.0.id).await? else {
                return Ok(Some("the user was signed out".to_owned()));
            };
            if used {
                db::sessions::touch(&mut *conn, &session).await?;
            }
            let current = CurrentSession(Arc::new(session));
            let company = Resource::Company(self.company);
            if current.authorize(Action::TerminalOpen, company).is_err() {
                return Ok(Some("the user may not open terminals any more".to_owned()));
            }
            let device = db::devices::get(&mut *conn, self.device).await?;
            if device.archived_at.is_some() || device.company_id != self.company {
                return Ok(Some("the device was archived or moved".to_owned()));
            }
            Ok::<_, db::Error>(
                turned_off(&mut conn, self.device)
                    .await?
                    .map(|policy| format!("the policy {policy} has Terminal off")),
            )
        };
        looked.await.unwrap_or_else(|e| {
            tracing::error!(error = %e, "looking whether a terminal may go on failed");
            None
        })
    }
}

/// The next message of a side; never, while it is not there. `None` once it
/// is lost.
async fn next(side: &mut Option<Side>) -> Option<Message> {
    match side {
        Some(side) => side.from.next().await?.ok(),
        None => std::future::pending().await,
    }
}
