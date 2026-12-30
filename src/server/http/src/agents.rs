// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The server's side of the agents' connections, for `rmm` and `remote`.
//!
//! Each of a device's two agents holds one WebSocket. [`Agents::serve`] runs
//! one: the challenge, the proof, then messages and heartbeats until it ends.
//! Which agents are online is known here and only here, in memory; the
//! database keeps when they were last seen. [`DeviceEvent`]s tell whoever is
//! watching what changed.

use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use axum::{
    extract::{
        WebSocketUpgrade,
        ws::{CloseFrame, Message, WebSocket, rejection::WebSocketUpgradeRejection},
    },
    response::Response,
};
use futures_util::{Sink, SinkExt};
use model::{AgentKind, CompanyId, Device, DeviceId, OffsetDateTime, RemoteSessionId, UserId};
use signing::{Handshake, PublicKey, Role};
use tokio::{
    sync::{Mutex as AsyncMutex, broadcast, mpsc, watch},
    time::{Instant, interval_at, timeout, timeout_at},
};
use wire::{
    AgentMessage, HANDSHAKE_LIMIT, HEARTBEAT_EVERY, Heartbeat, Hello, MAX_MESSAGE_BYTES,
    SILENCE_LIMIT, ServerMessage, ServerUrlChanged, Welcome, agent_message, close,
};

use crate::{ApiError, rate_limit::FailureLimiter};

/// How often a connected agent's "last seen" is written.
const SEEN_EVERY: Duration = Duration::from_secs(60);
/// Failed handshakes from one address in 15 minutes.
const FAILURES: u32 = 300;
/// Events a slow watcher may fall behind by before it is told to start over.
const EVENT_BACKLOG: usize = 4096;

/// The instance's server URL as agents need it: `https://` and a host, with
/// no path. `None` if it is not set, or not one agents can use.
pub fn agent_url(site_url: Option<&str>) -> Option<&str> {
    let url = site_url?;
    let host = url.strip_prefix("https://")?;
    // It becomes part of commands people paste into a shell.
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']');
    (!host.is_empty() && host.chars().all(plain)).then_some(url)
}

/// Something about a device changed.
#[derive(Debug, Clone)]
pub struct DeviceEvent {
    pub company_id: CompanyId,
    pub device_id: DeviceId,
    pub change: DeviceChange,
}

#[derive(Debug, Clone)]
pub enum DeviceChange {
    /// One of its agents connected or was lost.
    Status {
        agent: AgentKind,
        online: bool,
        at: OffsetDateTime,
    },
    /// It was enrolled or edited, or its agent reported something new.
    Updated(Arc<Device>),
    /// It was archived.
    Removed,
    /// A remote desktop session with it started, or ended (`None`).
    RemoteSession(Option<RemoteUser>),
}

/// Who has a remote desktop session with a device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteUser {
    pub session: RemoteSessionId,
    pub user: UserId,
    pub name: String,
}

/// What the server tells an agent once it has proved who it is.
#[derive(Debug, Clone, Default)]
pub struct Offer {
    /// The agent version it serves; `None` if it has none to serve.
    pub version: Option<String>,
    /// Agents spread an update over this long.
    pub update_spread: Duration,
}

enum Command {
    Say(Box<ServerMessage>),
    Close(u16, &'static str),
}

struct Connection {
    serial: u64,
    commands: mpsc::UnboundedSender<Command>,
    since: Instant,
    peer: Peer,
}

/// Whose message it is.
#[derive(Debug, Clone, Copy)]
pub struct Peer {
    pub device: DeviceId,
    pub company: CompanyId,
    pub agent: AgentKind,
    /// How many seconds its clock is ahead; 0 when that is not worth
    /// correcting.
    clock_ahead: i64,
}

/// Clocks this many seconds off or less are taken as right.
const CLOCK_TOLERANCE: i32 = 30;

impl Peer {
    /// The end of `span` from now, by the device's clock, in seconds since
    /// 1970.
    pub fn until(&self, span: Duration) -> i64 {
        let span = i64::try_from(span.as_secs()).unwrap_or(i64::MAX);
        OffsetDateTime::now_utc()
            .unix_timestamp()
            .saturating_add(self.clock_ahead)
            .saturating_add(span)
    }

    /// The right time for one by the device's clock, in milliseconds since
    /// 1970. `None` for one that is none.
    pub fn time(&self, ms: i64) -> Option<OffsetDateTime> {
        let ms = ms.checked_sub(self.clock_ahead.checked_mul(1000)?)?;
        OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000).ok()
    }
}

type Key = (DeviceId, AgentKind);

/// Every connected agent. Cheap to clone.
#[derive(Clone)]
pub struct Agents(Arc<Inner>);

struct Inner {
    pool: db::PgPool,
    connections: Mutex<HashMap<Key, Connection>>,
    /// Known here so that whoever shows a device can say so.
    remote_users: Mutex<HashMap<DeviceId, RemoteUser>>,
    serial: AtomicU64,
    events: broadcast::Sender<DeviceEvent>,
    failures: FailureLimiter,
    offer: Offer,
    /// Held while policies are sent, so that the last one sent is the latest.
    sending_policies: AsyncMutex<()>,
    /// True once the server is stopping.
    closing: watch::Sender<bool>,
}

impl Agents {
    pub fn new(pool: db::PgPool, offer: Offer) -> Self {
        Self(Arc::new(Inner {
            pool,
            connections: Mutex::new(HashMap::new()),
            remote_users: Mutex::new(HashMap::new()),
            serial: AtomicU64::new(0),
            events: broadcast::channel(EVENT_BACKLOG).0,
            failures: FailureLimiter::new(FAILURES),
            offer,
            sending_policies: AsyncMutex::new(()),
            closing: watch::Sender::new(false),
        }))
    }

    fn connections(&self) -> MutexGuard<'_, HashMap<Key, Connection>> {
        self.0.connections.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn is_online(&self, device: DeviceId, agent: AgentKind) -> bool {
        self.connections().contains_key(&(device, agent))
    }

    /// How long an agent has been connected; `None` if it is not.
    pub fn online_for(&self, device: DeviceId, agent: AgentKind) -> Option<Duration> {
        let connections = self.connections();
        Some(connections.get(&(device, agent))?.since.elapsed())
    }

    /// The end of `span` from now by an agent's clock: see [`Peer::until`].
    /// `None` if it is not connected.
    pub fn until(&self, device: DeviceId, agent: AgentKind, span: Duration) -> Option<i64> {
        let connections = self.connections();
        Some(connections.get(&(device, agent))?.peer.until(span))
    }

    /// Says something to an agent, if it is connected.
    pub fn say(&self, device: DeviceId, agent: AgentKind, message: impl Into<ServerMessage>) {
        if let Some(c) = self.connections().get(&(device, agent)) {
            let _ = c.commands.send(Command::Say(Box::new(message.into())));
        }
    }

    /// Sends these devices' agents the policy that applies to them now. Call
    /// it after a change is committed: an agent that connects later reads it
    /// from there.
    pub async fn send_policies(&self, devices: &[DeviceId]) -> Result<(), db::Error> {
        let _sending = self.0.sending_policies.lock().await;
        let connected: Vec<DeviceId> = devices
            .iter()
            .copied()
            .filter(|d| self.is_online(*d, AgentKind::Rmm) || self.is_online(*d, AgentKind::Remote))
            .collect();
        if connected.is_empty() {
            return Ok(());
        }
        let mut conn = self.0.pool.acquire().await?;
        let (of, policies) = db::policies::effective(&mut conn, &connected).await?;
        let messages: HashMap<_, _> = policies
            .iter()
            .filter_map(|p| Some((p.id, crate::policies::to_wire(p)?)))
            .collect();
        for (device, policy) in of {
            if let Some(message) = messages.get(&policy) {
                for agent in [AgentKind::Rmm, AgentKind::Remote] {
                    self.say(device, agent, message.clone());
                }
            }
        }
        Ok(())
    }

    /// Notes which policy an agent runs, and tells whoever is watching.
    pub async fn policy_applied(
        &self,
        peer: Peer,
        applied: &wire::PolicyApplied,
    ) -> Result<(), db::Error> {
        let version = i64::try_from(applied.version).unwrap_or(0);
        if db::policies::applied(
            &self.0.pool,
            peer.device,
            peer.agent,
            version,
            applied.remote_access,
        )
        .await?
        {
            let device = db::devices::get(&self.0.pool, peer.device).await?;
            self.publish(DeviceEvent {
                company_id: device.company_id,
                device_id: device.id,
                change: DeviceChange::Updated(Arc::new(device)),
            });
        }
        Ok(())
    }

    fn remote_users(&self) -> MutexGuard<'_, HashMap<DeviceId, RemoteUser>> {
        self.0
            .remote_users
            .lock()
            .unwrap_or_else(|p| p.into_inner())
    }

    /// Who has a remote desktop session with a device now.
    pub fn remote_user(&self, device: DeviceId) -> Option<RemoteUser> {
        self.remote_users().get(&device).cloned()
    }

    /// The devices with a remote desktop session now.
    pub fn in_session(&self) -> Vec<DeviceId> {
        self.remote_users().keys().copied().collect()
    }

    /// Notes who has a remote desktop session with a device, or that nobody
    /// has, and tells whoever is watching.
    pub fn set_remote_user(&self, device: DeviceId, company: CompanyId, user: Option<RemoteUser>) {
        let before = match user.clone() {
            Some(user) => self.remote_users().insert(device, user),
            None => self.remote_users().remove(&device),
        };
        if before != user {
            self.publish(DeviceEvent {
                company_id: company,
                device_id: device,
                change: DeviceChange::RemoteSession(user),
            });
        }
    }

    /// Every connected agent.
    pub fn online(&self) -> Vec<(DeviceId, AgentKind)> {
        self.connections().keys().copied().collect()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<DeviceEvent> {
        self.0.events.subscribe()
    }

    pub fn publish(&self, event: DeviceEvent) {
        // An error only means that nobody is watching.
        let _ = self.0.events.send(event);
    }

    fn disconnect(&self, device: DeviceId, code: u16, reason: &'static str) {
        let connections = self.connections();
        for agent in [AgentKind::Rmm, AgentKind::Remote] {
            if let Some(c) = connections.get(&(device, agent)) {
                let _ = c.commands.send(Command::Close(code, reason));
            }
        }
    }

    /// Disconnects both agents of a device that was archived. Call it after
    /// the change is committed: agents that connect later see it there.
    pub fn revoke(&self, device: DeviceId) {
        self.disconnect(device, close::REVOKED, "revoked");
    }

    /// Disconnects both agents of a device that got a new key.
    pub fn supersede(&self, device: DeviceId) {
        self.disconnect(device, close::SUPERSEDED, "superseded");
    }

    /// Tells every connected agent the instance's new address.
    pub fn server_url_changed(&self, site_url: Option<&str>) {
        let Some(url) = agent_url(site_url) else {
            return;
        };
        for c in self.connections().values() {
            let _ = c.commands.send(Command::Say(Box::new(
                ServerUrlChanged {
                    server_url: url.to_owned(),
                }
                .into(),
            )));
        }
    }

    /// Resolves when the server is stopping: whatever would otherwise keep a
    /// connection open for ever ends then.
    pub async fn closing(&self) {
        // The sender lives as long as `self`, so this cannot fail.
        let _ = self.0.closing.subscribe().wait_for(|c| *c).await;
    }

    /// Ends every connection, waiting up to `limit` until all have noted when
    /// their agent was last seen.
    pub async fn close(&self, limit: Duration) {
        self.0.closing.send_replace(true);
        let gone = async {
            while !self.connections().is_empty() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        if timeout(limit, gone).await.is_err() {
            tracing::warn!("some agents were still connected when the server stopped");
        }
    }

    /// Answers a WebSocket request with a connection for the `agent` of some
    /// device. `on_message` gets what the agent says beyond the handshake and
    /// heartbeats.
    pub fn accept<F>(
        &self,
        upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
        agent: AgentKind,
        ip: Option<IpAddr>,
        on_message: impl Fn(Peer, agent_message::Body) -> F + Send + Sync + 'static,
    ) -> Result<Response, ApiError>
    where
        F: Future<Output = ()> + Send,
    {
        self.0.failures.check(ip).map_err(ApiError::rate_limited)?;
        let upgrade = upgrade.map_err(|e| ApiError::bad_request(e.body_text()))?;
        let agents = self.clone();
        Ok(upgrade
            .max_message_size(MAX_MESSAGE_BYTES)
            .max_frame_size(MAX_MESSAGE_BYTES)
            .on_upgrade(move |socket| async move {
                agents.serve(socket, agent, ip, on_message).await;
            }))
    }

    /// Answers a WebSocket request of an agent that is for one terminal or
    /// remote session, as `role` says. It proves which device it is as ever,
    /// but makes that neither online nor offline. `on_open` gets the
    /// connection.
    pub fn accept_one<F>(
        &self,
        role: Role,
        upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
        ip: Option<IpAddr>,
        on_open: impl FnOnce(DeviceId, WebSocket) -> F + Send + 'static,
    ) -> Result<Response, ApiError>
    where
        F: Future<Output = ()> + Send,
    {
        self.0.failures.check(ip).map_err(ApiError::rate_limited)?;
        let upgrade = upgrade.map_err(|e| ApiError::bad_request(e.body_text()))?;
        let agents = self.clone();
        Ok(upgrade
            .max_message_size(MAX_MESSAGE_BYTES)
            .max_frame_size(MAX_MESSAGE_BYTES)
            .on_upgrade(move |mut socket| async move {
                let opened = timeout(HANDSHAKE_LIMIT, async {
                    let proved = agents.prove(&mut socket, role).await?;
                    send(&mut socket, Welcome::default()).await?;
                    Ok(proved.device)
                });
                match opened.await.unwrap_or(Err(Refused::Silent)) {
                    Ok(device) => on_open(device, socket).await,
                    Err(refused) => {
                        tracing::debug!(?ip, %refused, "a connection for one session refused");
                        if matches!(refused, Refused::Proof) {
                            agents.0.failures.failed(ip);
                        }
                        end(socket, close::REFUSED, "refused").await;
                    }
                }
            }))
    }

    async fn serve<F>(
        &self,
        mut socket: WebSocket,
        agent: AgentKind,
        ip: Option<IpAddr>,
        on_message: impl Fn(Peer, agent_message::Body) -> F + Send + Sync,
    ) where
        F: Future<Output = ()> + Send,
    {
        let opened = tokio::select! {
            r = timeout(HANDSHAKE_LIMIT, self.handshake(&mut socket, agent, ip)) => {
                r.unwrap_or(Err(Refused::Silent))
            }
            () = self.closing() => return end(socket, close::GOING_AWAY, "stopping").await,
        };
        let mut open = match opened {
            Ok(open) => open,
            Err(refused) => {
                tracing::debug!(%agent, ?ip, %refused, "agent refused");
                if matches!(refused, Refused::Proof) {
                    self.0.failures.failed(ip);
                }
                let (code, reason) = match refused {
                    Refused::Revoked => (close::REVOKED, "revoked"),
                    Refused::Failed(_) => (1011, "try again"),
                    _ => (close::REFUSED, "refused"),
                };
                return end(socket, code, reason).await;
            }
        };

        let (code, reason) = self.converse(&mut socket, &mut open, &on_message).await;
        let (device, silent) = (open.peer.device, open.heard.elapsed());
        if open.is_current()
            && let Err(e) = db::devices::seen(&self.0.pool, device, agent, silent).await
        {
            tracing::warn!(%device, error = %e, "noting when an agent was last seen failed");
        }
        // Offline from here on.
        drop(open);
        end(socket, code, reason).await;
    }

    /// Challenges whoever connected and checks the answer: which device it is.
    async fn prove(&self, socket: &mut WebSocket, role: Role) -> Result<Proved, Refused> {
        let nonce = signing::challenge().map_err(|e| Refused::Failed(e.to_string()))?;
        send(
            socket,
            wire::Challenge {
                nonce: nonce.to_vec(),
            },
        )
        .await?;
        let hello = loop {
            match socket.recv().await {
                Some(Ok(Message::Binary(frame))) => match AgentMessage::from_frame(&frame) {
                    Ok(Some(agent_message::Body::Hello(hello))) => break hello,
                    _ => return Err(Refused::Malformed),
                },
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                _ => return Err(Refused::Silent),
            }
        };
        let (device, credentials) = self.check(role, &nonce, &hello).await?;
        Ok(Proved {
            device,
            credentials,
            hello,
        })
    }

    /// Challenges the agent and checks its answer. On success the agent is
    /// online.
    async fn handshake(
        &self,
        socket: &mut WebSocket,
        agent: AgentKind,
        ip: Option<IpAddr>,
    ) -> Result<Open, Refused> {
        let role = match agent {
            AgentKind::Rmm => Role::Rmm,
            AgentKind::Remote => Role::Remote,
        };
        let Proved {
            device,
            credentials,
            hello,
        } = self.prove(socket, role).await?;

        // Registered first, then checked against the database once more: a
        // device archived in between is either seen here or told to close.
        let ahead = clock_ahead(hello.clock_ms, OffsetDateTime::now_utc());
        let mut open = self.register(Peer {
            device,
            company: credentials.company_id,
            agent,
            clock_ahead: ahead
                .filter(|s| s.abs() > CLOCK_TOLERANCE)
                .unwrap_or(0)
                .into(),
        });
        let accepted = db::devices::connected(
            &self.0.pool,
            device,
            &db::devices::Connected {
                agent,
                version: &hello.version,
                public_key: &credentials.public_key,
                server_host: &hello.host,
                ip,
                clock_offset: ahead,
            },
        )
        .await?;
        if !accepted {
            return Err(Refused::Revoked);
        }
        open.announce();

        let site_url = db::settings::branding(&self.0.pool).await?.site_url;
        send(
            socket,
            Welcome {
                agent_version: self.0.offer.version.clone().unwrap_or_default(),
                update_spread_seconds: u32::try_from(self.0.offer.update_spread.as_secs())
                    .unwrap_or(u32::MAX),
                server_url: agent_url(site_url.as_deref())
                    .unwrap_or_default()
                    .to_owned(),
            },
        )
        .await?;
        // Read after it was registered: a change since then is sent as well.
        let mut conn = self.0.pool.acquire().await.map_err(db::Error::from)?;
        let (_, policies) = db::policies::effective(&mut conn, &[device]).await?;
        drop(conn);
        if let Some(policy) = policies.first().and_then(crate::policies::to_wire) {
            send(socket, policy).await?;
        }
        Ok(open)
    }

    async fn check(
        &self,
        role: Role,
        nonce: &[u8],
        hello: &Hello,
    ) -> Result<(DeviceId, db::devices::Credentials), Refused> {
        let device: DeviceId = hello.device_id.parse().map_err(|_| Refused::Proof)?;
        if hello.version.parse::<signing::manifest::Version>().is_err() {
            return Err(Refused::Malformed);
        }
        let credentials = db::devices::credentials(&self.0.pool, device)
            .await?
            .ok_or(Refused::Proof)?;
        let key = PublicKey::from_bytes(&credentials.public_key).map_err(|_| Refused::Proof)?;
        Handshake {
            challenge: nonce,
            device_id: &hello.device_id,
            role,
            host: &hello.host,
        }
        .verify(&key, &hello.signature)
        .map_err(|_| Refused::Proof)?;
        // Signed for this instance: under the name the device already uses,
        // or the instance's present one. Under any other, someone in between
        // passed the challenge on.
        if hello.host != credentials.server_host {
            let site = db::settings::branding(&self.0.pool).await?.site_url;
            if agent_url(site.as_deref())
                .and_then(signing::host_of)
                .as_ref()
                != Some(&hello.host)
            {
                return Err(Refused::Proof);
            }
        }
        if credentials.archived {
            return Err(Refused::Revoked);
        }
        Ok((device, credentials))
    }

    fn register(&self, peer: Peer) -> Open {
        let (commands, inbox) = mpsc::unbounded_channel();
        let serial = self.0.serial.fetch_add(1, Ordering::Relaxed);
        let connection = Connection {
            serial,
            commands,
            since: Instant::now(),
            peer,
        };
        let old = self
            .connections()
            .insert((peer.device, peer.agent), connection);
        if let Some(old) = old {
            let _ = old
                .commands
                .send(Command::Close(close::SUPERSEDED, "superseded"));
        }
        Open {
            agents: self.clone(),
            peer,
            serial,
            inbox,
            heard: Instant::now(),
            announced: false,
        }
    }

    /// Runs an open connection until it ends; how to close it.
    async fn converse<F>(
        &self,
        socket: &mut WebSocket,
        open: &mut Open,
        on_message: &(impl Fn(Peer, agent_message::Body) -> F + Send + Sync),
    ) -> (u16, &'static str)
    where
        F: Future<Output = ()> + Send,
    {
        const LOST: (u16, &str) = (1000, "lost");
        let mut heartbeat = Instant::now() + HEARTBEAT_EVERY;
        let mut noted = interval_at(Instant::now() + SEEN_EVERY, SEEN_EVERY);
        let closing = self.closing();
        tokio::pin!(closing);
        loop {
            tokio::select! {
                frame = socket.recv() => {
                    let Some(Ok(frame)) = frame else { return LOST };
                    open.heard = Instant::now();
                    let Message::Binary(frame) = frame else {
                        if matches!(frame, Message::Close(_)) {
                            return LOST;
                        }
                        continue;
                    };
                    match AgentMessage::from_frame(&frame) {
                        Ok(None | Some(agent_message::Body::Heartbeat(_) | agent_message::Body::Hello(_))) => {}
                        Ok(Some(body)) => {
                            let work = on_message(open.peer, body);
                            let there = beating(work, &mut heartbeat, socket).await;
                            // Nobody listened to it meanwhile.
                            open.heard = Instant::now();
                            if !there {
                                return LOST;
                            }
                        }
                        Err(_) => return (close::REFUSED, "malformed"),
                    }
                }
                command = open.inbox.recv() => {
                    let message = match command {
                        Some(Command::Say(message)) => *message,
                        Some(Command::Close(code, reason)) => return (code, reason),
                        None => return LOST,
                    };
                    if send(socket, message).await.is_err() {
                        return LOST;
                    }
                    heartbeat = Instant::now() + HEARTBEAT_EVERY;
                }
                () = tokio::time::sleep_until(heartbeat) => {
                    if send(socket, Heartbeat {}).await.is_err() {
                        return LOST;
                    }
                    heartbeat = Instant::now() + HEARTBEAT_EVERY;
                }
                () = tokio::time::sleep_until(open.heard + SILENCE_LIMIT) => {
                    return (1000, "silent");
                }
                _ = noted.tick() => {
                    let ago = open.heard.elapsed();
                    if let Err(e) = db::devices::seen(&self.0.pool, open.peer.device, open.peer.agent, ago).await {
                        tracing::warn!(device = %open.peer.device, error = %e, "noting that an agent is connected failed");
                    }
                }
                () = &mut closing => return (close::GOING_AWAY, "stopping"),
            }
        }
    }
}

/// Does something with what an agent has said, which may have to wait while
/// many of them say something at once. The agent would take the silence for a
/// lost connection, so it gets its heartbeats meanwhile. Whether it is still
/// there; the work is done in any case.
async fn beating(
    work: impl Future<Output = ()>,
    heartbeat: &mut Instant,
    socket: &mut (impl Sink<Message> + Unpin),
) -> bool {
    tokio::pin!(work);
    let mut there = true;
    while timeout_at(*heartbeat, &mut work).await.is_err() {
        there = there && send(socket, Heartbeat {}).await.is_ok();
        *heartbeat = Instant::now() + HEARTBEAT_EVERY;
    }
    there
}

/// What an agent says, fit to be stored and shown.
pub fn short(text: &str, max: usize) -> String {
    text.chars().filter(|c| !c.is_control()).take(max).collect()
}

/// Writes an agent's failed or refused update to the audit log, where people
/// see it.
pub async fn record_update_problem(
    pool: &db::PgPool,
    peer: Peer,
    problem: &wire::UpdateProblem,
) -> Result<(), db::Error> {
    let action = match problem.kind() {
        wire::update_problem::Kind::RolledBack => "device.update_rolled_back",
        _ => "device.update_refused",
    };
    db::audit::record(
        pool,
        &db::audit::Entry {
            actor_id: None,
            company_id: Some(peer.company),
            action,
            resource_type: "device",
            resource_id: Some(peer.device.as_uuid()),
            ip: None,
            detail: serde_json::json!({
                "agent": peer.agent.as_str(),
                "version": short(&problem.version, 32),
                "reason": short(&problem.reason, 500),
            }),
        },
    )
    .await?;
    Ok(())
}

/// Writes what a device refused to do to the audit log, where people see it.
pub async fn record_command_refused(
    pool: &db::PgPool,
    peer: Peer,
    refused: &wire::CommandRefused,
) -> Result<(), db::Error> {
    use wire::command_refused::Purpose;

    let command = match refused.purpose() {
        Purpose::Job => "task",
        Purpose::Terminal => "terminal",
        Purpose::CommandKey => "command key",
        Purpose::UpdatePolicy => "update policy",
        Purpose::RemoteSession => "remote session",
        Purpose::Uninstall => "uninstall",
        Purpose::Unspecified => "unknown",
    };
    db::audit::record(
        pool,
        &db::audit::Entry {
            actor_id: None,
            company_id: Some(peer.company),
            action: "device.command_refused",
            resource_type: "device",
            resource_id: Some(peer.device.as_uuid()),
            ip: None,
            detail: serde_json::json!({
                "command": command,
                "id": short(&refused.id, 36),
                "reason": short(&refused.reason, 500),
            }),
        },
    )
    .await?;
    Ok(())
}

/// A device that has shown it is the one it says.
struct Proved {
    device: DeviceId,
    credentials: db::devices::Credentials,
    hello: Hello,
}

/// Why a handshake did not succeed.
#[derive(Debug, thiserror::Error)]
enum Refused {
    #[error("it did not prove who it is")]
    Proof,
    #[error("the device was archived")]
    Revoked,
    #[error("it did not answer")]
    Silent,
    #[error("its message was malformed")]
    Malformed,
    #[error("{0}")]
    Failed(String),
}

impl From<db::Error> for Refused {
    fn from(e: db::Error) -> Self {
        tracing::error!(error = %e, "an agent's handshake failed");
        Self::Failed(e.to_string())
    }
}

/// A connection whose agent has proved who it is. It is online until this is
/// dropped, however that comes about.
struct Open {
    agents: Agents,
    peer: Peer,
    serial: u64,
    inbox: mpsc::UnboundedReceiver<Command>,
    heard: Instant,
    announced: bool,
}

impl Open {
    /// Whether no newer connection of the same agent has taken its place.
    fn is_current(&self) -> bool {
        self.agents
            .connections()
            .get(&(self.peer.device, self.peer.agent))
            .is_some_and(|c| c.serial == self.serial)
    }

    fn publish(&self, online: bool, at: OffsetDateTime) {
        self.agents.publish(DeviceEvent {
            company_id: self.peer.company,
            device_id: self.peer.device,
            change: DeviceChange::Status {
                agent: self.peer.agent,
                online,
                at,
            },
        });
    }

    fn announce(&mut self) {
        self.announced = true;
        self.publish(true, OffsetDateTime::now_utc());
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        let mut connections = self.agents.connections();
        let key = (self.peer.device, self.peer.agent);
        if connections
            .get(&key)
            .is_none_or(|c| c.serial != self.serial)
        {
            return;
        }
        connections.remove(&key);
        drop(connections);
        if self.announced {
            self.publish(false, OffsetDateTime::now_utc() - self.heard.elapsed());
        }
    }
}

/// How many seconds a device's clock is ahead of `now`; `None` if it did not
/// say.
fn clock_ahead(clock_ms: i64, now: OffsetDateTime) -> Option<i32> {
    if clock_ms == 0 {
        return None;
    }
    let ahead = i128::from(clock_ms) - now.unix_timestamp_nanos() / 1_000_000;
    // Beyond 68 years it is wrong in any case.
    i32::try_from(ahead / 1000).ok()
}

async fn send(
    socket: &mut (impl Sink<Message> + Unpin),
    message: impl Into<ServerMessage>,
) -> Result<(), Refused> {
    let frame = Message::Binary(message.into().to_frame().into());
    // A peer that is gone may leave the buffers full and never fail.
    match timeout(SILENCE_LIMIT, socket.send(frame)).await {
        Ok(Ok(())) => Ok(()),
        _ => Err(Refused::Silent),
    }
}

async fn end(mut socket: WebSocket, code: u16, reason: &'static str) {
    let frame = Message::Close(Some(CloseFrame {
        code,
        reason: reason.into(),
    }));
    // Then wait for the peer's own close, so the reason is not lost to a reset.
    let _ = timeout(Duration::from_secs(5), async {
        if socket.send(frame).await.is_ok() {
            while let Some(Ok(_)) = socket.recv().await {}
        }
    })
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn an_agent_hears_something_while_what_it_said_waits() {
        let began = Instant::now();
        let mut heartbeat = began + HEARTBEAT_EVERY;
        let mut heard = Vec::new();
        let mut agent = Box::pin(futures_util::sink::unfold(&mut heard, async |heard, m| {
            assert!(matches!(m, Message::Binary(_)));
            heard.push(began.elapsed());
            Ok::<_, axum::Error>(heard)
        }));
        let work = tokio::time::sleep(SILENCE_LIMIT * 2 + HEARTBEAT_EVERY / 2);
        assert!(beating(work, &mut heartbeat, &mut agent).await);
        drop(agent);
        assert_eq!(heard.len(), 5);
        assert!(heard.windows(2).all(|h| h[1] - h[0] < SILENCE_LIMIT));

        // One that is gone is not told more, but what it said is dealt with.
        let mut tries = 0;
        let mut gone = Box::pin(futures_util::sink::unfold(&mut tries, async |tries, _| {
            *tries += 1;
            Err::<&mut i32, _>(Refused::Silent)
        }));
        let mut done = false;
        let work = async {
            tokio::time::sleep(SILENCE_LIMIT * 2).await;
            done = true;
        };
        assert!(!beating(work, &mut heartbeat, &mut gone).await);
        drop(gone);
        assert!(done);
        assert_eq!(tries, 1);
    }

    #[test]
    fn a_wrong_clock_is_corrected_and_a_nearly_right_one_is_not() {
        let now = OffsetDateTime::from_unix_timestamp(1_800_000_000)
            .unwrap_or(OffsetDateTime::UNIX_EPOCH);
        assert_eq!(clock_ahead(0, now), None);
        assert_eq!(clock_ahead(1_800_000_020_900, now), Some(20));
        assert_eq!(clock_ahead(1_799_996_400_000, now), Some(-3600));
        assert_eq!(clock_ahead(i64::MAX, now), None);
        let peer = Peer {
            device: DeviceId::new(),
            company: CompanyId::new(),
            agent: AgentKind::Rmm,
            clock_ahead: -3600,
        };
        assert_eq!(peer.time(1_799_996_400_000), Some(now));
        assert_eq!(peer.time(i64::MAX), None);
    }

    #[test]
    fn only_a_plain_https_address_is_given_to_agents() {
        for good in [
            "https://outpost.example.com",
            "https://outpost.example.com:8443",
        ] {
            assert_eq!(agent_url(Some(good)), Some(good));
        }
        for bad in [
            "http://outpost.example.com",
            "https://example.com/outpost",
            "https://a'b.example.com",
            "https://$(id).example.com",
            "https://",
        ] {
            assert_eq!(agent_url(Some(bad)), None, "{bad}");
        }
        assert_eq!(agent_url(None), None);
    }
}
