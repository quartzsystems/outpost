// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A session while it is open: a viewer on one side, a device on the other,
//! and this in between.
//!
//! What either says to the other is sealed, and passed on as it is. Each
//! direction is one loop that reads a frame and waits until it is written
//! before it reads the next, so a session holds at most one frame each way
//! beside the connections' own buffers, however slow either side is.

use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use authz::{Action, Actor, Resource};
use axum::extract::ws::{Message, WebSocket};
use futures_util::{
    SinkExt, StreamExt,
    stream::{SplitSink, SplitStream},
};
use http::agents::{DeviceChange, RemoteUser, short};
use model::{AgentKind, CompanyId, Device, DeviceId, RemoteSessionId, User, UserId};
use signing::{Command, PublicKey, Purpose, SessionKey};
use tokio::{
    sync::{broadcast, mpsc},
    task::JoinHandle,
    time::{Instant, sleep_until, timeout, timeout_at},
};
use wire::{
    COMMAND_GOOD_FOR, HANDSHAKE_LIMIT, HEARTBEAT_EVERY, Message as _, OpenRemoteSession,
    RemoteTicket, SILENCE_LIMIT,
    remote::{
        About, Apart, Codec, DeviceKey, Ended, Frame, Joined, Ping, SessionOrder, ViewerWelcome,
        What, relay,
    },
};

use crate::{
    Remote,
    sessions::{Arrived, Event, frame, next_relay, secret, turned_off},
};

/// How long a device has to answer.
const ANSWER_LIMIT: Duration = Duration::from_secs(20);
/// Between looks at whether the user still may.
const LOOK_EVERY: Duration = Duration::from_secs(5);
const GOODBYE: Duration = Duration::from_secs(2);

/// One side's connection.
struct Side {
    from: SplitStream<WebSocket>,
    to: SplitSink<WebSocket, Message>,
}

impl From<WebSocket> for Side {
    fn from(socket: WebSocket) -> Self {
        let (to, from) = socket.split();
        Self { from, to }
    }
}

impl Side {
    /// `false` once it is lost.
    async fn say(&mut self, message: Message) -> bool {
        matches!(
            timeout(SILENCE_LIMIT, self.to.send(message)).await,
            Ok(Ok(()))
        )
    }

    /// Says why it is over, and hears the other side out: closing with
    /// something unread would take back what was said last.
    fn finish(mut self, reason: &str) {
        let ended = frame(Ended {
            reason: reason.to_owned(),
        });
        tokio::spawn(timeout(GOODBYE, async move {
            if self.to.send(ended).await.is_ok() && self.to.close().await.is_ok() {
                while let Some(Ok(_)) = self.from.next().await {}
            }
        }));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Who {
    Viewer,
    Device,
}

/// Why the two are no longer joined.
enum Parted {
    Lost(Who),
    Event(Event),
    Over(String),
}

#[derive(Default)]
struct Counts {
    to_viewer: AtomicU64,
    to_device: AtomicU64,
}

/// What is written down about a session while it goes on.
enum Note {
    About(About),
    Happened(&'static str, Option<bool>),
}

/// Neither side may fill the database.
const NOTES: usize = 1000;

/// Writes the notes down, in their order and without holding anybody up.
async fn write_down(remote: Remote, id: RemoteSessionId, mut notes: mpsc::Receiver<Note>) {
    let mut written = 0;
    while let Some(note) = notes.recv().await {
        written += 1;
        if written > NOTES {
            // Whoever sends is not to find it full either.
            continue;
        }
        let done = match note {
            Note::About(a) => {
                let codec = match a.codec() {
                    Codec::H264 => "h264",
                    Codec::Tiles => "tiles",
                    Codec::Plain => "plain",
                    Codec::Unspecified => "",
                };
                let (encoder, capture) = (short(&a.encoder, 200), short(&a.capture, 200));
                db::remote_sessions::about(&remote.pool, id, codec, &encoder, &capture).await
            }
            Note::Happened(what, on) => {
                db::remote_sessions::happened(&remote.pool, id, what, on).await
            }
        };
        if let Err(e) = done {
            tracing::error!(error = %e, "noting something about a remote session failed");
        }
    }
}

/// What this side may say it was, by its name in the database.
fn named(who: Who, what: What) -> Option<&'static str> {
    Some(match (who, what) {
        (Who::Viewer, What::SuspendInput) => "suspend_input",
        (Who::Device, What::BlockInput) => "block_input",
        (Who::Device, What::BlankScreens) => "blank_screens",
        (Who::Device, What::StayAwake) => "stay_awake",
        (Who::Device, What::ShareClipboard) => "share_clipboard",
        (Who::Device, What::SecureAttention) => "secure_attention",
        (Who::Device, What::TypeClipboard) => "type_clipboard",
        _ => return None,
    })
}

pub struct Session {
    remote: Remote,
    id: RemoteSessionId,
    device: DeviceId,
    device_name: String,
    company: CompanyId,
    user: UserId,
    user_name: String,
    viewer: Option<Side>,
    on_device: Option<Side>,
    /// The viewer's half of the exchange: it is signed, so it stays.
    viewer_key: Vec<u8>,
    /// The device's half, which stays, too.
    device_key: Option<DeviceKey>,
    epoch: u32,
    counts: Counts,
    notes: mpsc::Sender<Note>,
    /// Ends once everything is written.
    writer: Option<JoinHandle<()>>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.remote.sessions.open().remove(&self.id);
        // Only its own: the next may have begun.
        let shown = self.remote.agents.remote_user(self.device);
        if shown.is_some_and(|u| u.session == self.id) {
            self.remote
                .agents
                .set_remote_user(self.device, self.company, None);
        }
    }
}

impl Session {
    pub fn new(remote: &Remote, id: RemoteSessionId, device: &Device, user: &User) -> Self {
        let (notes, noted) = mpsc::channel(64);
        Self {
            notes,
            writer: Some(tokio::spawn(write_down(remote.clone(), id, noted))),
            remote: remote.clone(),
            id,
            device: device.id,
            device_name: device.friendly_name.clone(),
            company: device.company_id,
            user: user.id,
            user_name: format!("{} {}", user.first_name, user.last_name)
                .trim()
                .to_owned(),
            viewer: None,
            on_device: None,
            viewer_key: Vec::new(),
            device_key: None,
            epoch: 0,
            counts: Counts::default(),
        }
    }

    pub async fn run(mut self, mut inbox: mpsc::UnboundedReceiver<Event>) {
        let watch = Watch {
            remote: self.remote.clone(),
            device: self.device,
            company: self.company,
            user: self.user,
        };
        let reason = tokio::select! {
            reason = self.converse(&mut inbox) => reason,
            reason = watch.until_over() => reason,
        };
        tracing::info!(id = %self.id, device = %self.device, reason, "a remote session ended");
        // What was said last is written before it is over.
        self.notes = mpsc::channel(1).0;
        if let Some(writer) = self.writer.take() {
            let _ = timeout(GOODBYE, writer).await;
        }
        let outcome = db::remote_sessions::Outcome {
            bytes_to_viewer: self.counts.to_viewer.load(Ordering::Relaxed).cast_signed(),
            bytes_to_device: self.counts.to_device.load(Ordering::Relaxed).cast_signed(),
            reason,
        };
        if let Err(e) = db::remote_sessions::ended(&self.remote.pool, self.id, &outcome).await {
            tracing::error!(error = %e, "noting that a remote session ended failed");
        }
        for side in [self.viewer.take(), self.on_device.take()]
            .into_iter()
            .flatten()
        {
            side.finish(&outcome.reason);
        }
        // A viewer that came at the last moment is told as well.
        inbox.close();
        while let Ok(event) = inbox.try_recv() {
            if let Event::Viewer(v) = event {
                Side::from(v.socket).finish(&outcome.reason);
            }
        }
    }

    /// Joins the two whenever both are there, until it is over; why it is.
    async fn converse(&mut self, inbox: &mut mpsc::UnboundedReceiver<Event>) -> String {
        let mut until = Instant::now() + self.remote.limits.ticket;
        loop {
            let parted = if self.viewer.is_some() && self.on_device.is_some() {
                self.joined(inbox).await
            } else {
                self.apart(inbox, until).await
            };
            match parted {
                Parted::Over(reason) => return reason,
                Parted::Lost(who) => {
                    let (lost, other) = match who {
                        Who::Viewer => (&mut self.viewer, &mut self.on_device),
                        Who::Device => (&mut self.on_device, &mut self.viewer),
                    };
                    *lost = None;
                    until = Instant::now() + self.remote.limits.away;
                    if let Some(other) = other
                        && !other.say(frame(Apart {})).await
                    {
                        // Noticed when it is listened to.
                        tracing::debug!(id = %self.id, "both sides of a remote session are gone");
                    }
                    self.note_viewer();
                }
                Parted::Event(Event::End(reason)) => return reason,
                Parted::Event(Event::Viewer(v)) => {
                    if let Err(reason) = self.viewer_arrived(*v, &mut until).await {
                        return reason;
                    }
                }
                Parted::Event(Event::Device(socket)) => {
                    if let Err(reason) = self.device_arrived(*socket).await {
                        return reason;
                    }
                }
            }
        }
    }

    fn note_viewer(&self) {
        if let Some(open) = self.remote.sessions.open().get_mut(&self.id) {
            open.has_viewer = self.viewer.is_some();
        }
    }

    /// A viewer is here. The first has the device called; one that comes back
    /// must have the key it had.
    async fn viewer_arrived(
        &mut self,
        Arrived { socket, key }: Arrived,
        until: &mut Instant,
    ) -> Result<(), String> {
        let first = self.viewer_key.is_empty();
        if key.len() != 32 || !(first || key == self.viewer_key) {
            Side::from(socket).finish("the viewer's key is not the session's");
            return if first {
                Err("the viewer had no proper key".to_owned())
            } else {
                Ok(())
            };
        }
        self.viewer_key = key;
        let failed = |e: &dyn std::fmt::Display| {
            tracing::error!(error = %e, "a remote session cannot start");
            "the server failed".to_owned()
        };
        let secret = secret().map_err(|e| failed(&e))?;
        let credentials = db::devices::credentials(&self.remote.pool, self.device)
            .await
            .map_err(|e| failed(&e))?
            .ok_or("the device is gone")?;
        let mut viewer = Side::from(socket);
        let welcome = ViewerWelcome {
            session_id: self.id.to_string(),
            secret: secret.clone().into_bytes(),
            device_id: self.device.to_string(),
            device_name: self.device_name.clone(),
            device_key: credentials.public_key,
        };
        if let Some(open) = self.remote.sessions.open().get_mut(&self.id) {
            open.secret = Some(signing::sha256(secret.as_bytes()));
        }
        let mut there = viewer.say(frame(welcome)).await;
        if let Some(key) = &self.device_key {
            there &= viewer.say(frame(key.clone())).await;
        }
        // The one before is closed by being dropped.
        self.viewer = there.then_some(viewer);
        self.note_viewer();
        if first {
            *until = Instant::now() + ANSWER_LIMIT;
            self.call_device()?;
        }
        Ok(())
    }

    /// Sends the device its order.
    fn call_device(&self) -> Result<(), String> {
        let expires_at = self
            .remote
            .agents
            .until(self.device, AgentKind::Remote, COMMAND_GOOD_FOR)
            .ok_or("the device went offline")?;
        let order = SessionOrder {
            viewer_key: self.viewer_key.clone(),
        }
        .encode_to_vec();
        let signature = self.remote.command_keys.sign(&Command {
            purpose: Purpose::RemoteSession,
            device_id: &self.device.to_string(),
            id: &self.id.to_string(),
            expires_at,
            content: &order,
        });
        if let Some(open) = self.remote.sessions.open().get_mut(&self.id) {
            open.signature = Some(signature.clone());
        }
        self.remote.agents.say(
            self.device,
            AgentKind::Remote,
            OpenRemoteSession {
                ticket: Some(RemoteTicket {
                    session_id: self.id.to_string(),
                    expires_at,
                    signature,
                    order,
                }),
            },
        );
        Ok(())
    }

    /// The device is here, and says its half of the exchange first.
    async fn device_arrived(&mut self, mut socket: WebSocket) -> Result<(), String> {
        let key = match timeout(HANDSHAKE_LIMIT, next_relay(&mut socket)).await {
            Ok(Some(relay::Body::DeviceKey(key))) => key,
            Ok(Some(relay::Body::Ended(e))) => return Err(said(&e.reason)),
            // Lost again already. It may come back.
            _ => return Ok(()),
        };
        let credentials = db::devices::credentials(&self.remote.pool, self.device)
            .await
            .ok()
            .flatten()
            .ok_or("the device is gone")?;
        // The viewer checks this, too, and does not take our word for it.
        let good = PublicKey::from_bytes(&credentials.public_key).is_ok_and(|by| {
            SessionKey {
                session_id: &self.id.to_string(),
                viewer: &self.viewer_key,
                device: &key.key,
            }
            .verify(&by, &key.signature)
            .is_ok()
        });
        let same = self.device_key.as_ref().is_none_or(|k| k.key == key.key);
        if !(good && same) {
            Side::from(socket).finish("the key is not signed by this device");
            return Err("the device's key for the session was not its own".to_owned());
        }
        if self.device_key.is_none()
            && let Some(viewer) = &mut self.viewer
            && !viewer.say(frame(key.clone())).await
        {
            self.viewer = None;
        }
        self.device_key = Some(key);
        self.on_device = Some(socket.into());
        Ok(())
    }

    /// Passes on what both say, until something happens.
    async fn joined(&mut self, inbox: &mut mpsc::UnboundedReceiver<Event>) -> Parted {
        self.epoch += 1;
        let epoch = self.epoch;
        let (Some(viewer), Some(device)) = (&mut self.viewer, &mut self.on_device) else {
            return Parted::Lost(Who::Viewer);
        };
        if !device.say(frame(Joined { epoch })).await {
            return Parted::Lost(Who::Device);
        }
        if !viewer.say(frame(Joined { epoch })).await {
            return Parted::Lost(Who::Viewer);
        }
        if epoch == 1 {
            let who = RemoteUser {
                session: self.id,
                user: self.user,
                name: self.user_name.clone(),
            };
            self.remote
                .agents
                .set_remote_user(self.device, self.company, Some(who));
            if let Err(e) = db::remote_sessions::started(&self.remote.pool, self.id).await {
                tracing::error!(error = %e, "noting that a remote session started failed");
            }
        }
        let to_device = pass_on(
            Who::Viewer,
            &mut viewer.from,
            &mut device.to,
            epoch,
            &self.counts.to_device,
            &self.notes,
        );
        let to_viewer = pass_on(
            Who::Device,
            &mut device.from,
            &mut viewer.to,
            epoch,
            &self.counts.to_viewer,
            &self.notes,
        );
        tokio::select! {
            parted = to_device => parted,
            parted = to_viewer => parted,
            event = inbox.recv() => match event {
                Some(event) => Parted::Event(event),
                None => Parted::Over("it was given up".to_owned()),
            },
        }
    }

    /// Waits for whoever is not there, and keeps the other.
    async fn apart(
        &mut self,
        inbox: &mut mpsc::UnboundedReceiver<Event>,
        until: Instant,
    ) -> Parted {
        let waiting = match (&self.viewer, &self.on_device) {
            (None, _) if self.viewer_key.is_empty() => "the viewer did not connect",
            (_, None) if self.device_key.is_none() => "the device did not answer",
            (Some(_), None) => "the device was gone for 30 seconds",
            _ => "the viewer was gone for 30 seconds",
        };
        let (who, side) = match (&mut self.viewer, &mut self.on_device) {
            (Some(viewer), _) => (Who::Viewer, Some(viewer)),
            (None, Some(device)) => (Who::Device, Some(device)),
            (None, None) => (Who::Viewer, None),
        };
        let listen = async {
            let Some(side) = side else {
                return std::future::pending().await;
            };
            let mut ping = Instant::now() + HEARTBEAT_EVERY;
            let mut silent = Instant::now() + SILENCE_LIMIT;
            loop {
                tokio::select! {
                    message = side.from.next() => {
                        silent = Instant::now() + SILENCE_LIMIT;
                        if let Some(parted) = heard(who, message, &self.notes) {
                            return parted;
                        }
                    }
                    () = sleep_until(ping) => {
                        ping += HEARTBEAT_EVERY;
                        if !side.say(frame(Ping {})).await {
                            return Parted::Lost(who);
                        }
                    }
                    () = sleep_until(silent) => return Parted::Lost(who),
                }
            }
        };
        tokio::select! {
            event = inbox.recv() => match event {
                Some(event) => Parted::Event(event),
                None => Parted::Over("it was given up".to_owned()),
            },
            // Losing the other as well does not give the first more time.
            parted = listen => match parted {
                Parted::Lost(who) => {
                    match who {
                        Who::Viewer => self.viewer = None,
                        Who::Device => self.on_device = None,
                    }
                    self.note_viewer();
                    match timeout_at(until, inbox.recv()).await {
                        Ok(Some(event)) => Parted::Event(event),
                        _ => Parted::Over("both sides were gone".to_owned()),
                    }
                }
                other => other,
            },
            () = sleep_until(until) => Parted::Over(waiting.to_owned()),
        }
    }
}

fn said(reason: &str) -> String {
    let reason = short(reason, 300);
    if reason.is_empty() {
        "disconnected".to_owned()
    } else {
        reason
    }
}

/// What a message that is not for the other side means; `None`: nothing.
fn heard(
    who: Who,
    message: Option<Result<Message, axum::Error>>,
    notes: &mpsc::Sender<Note>,
) -> Option<Parted> {
    let frame = match message {
        Some(Ok(Message::Binary(frame))) => frame,
        Some(Ok(Message::Ping(_) | Message::Pong(_))) => return None,
        _ => return Some(Parted::Lost(who)),
    };
    match Frame::read(frame) {
        Ok(Some(Frame::Relay(relay::Body::Ended(e)))) => Some(Parted::Over(said(&e.reason))),
        Ok(Some(Frame::Relay(relay::Body::About(a)))) if who == Who::Device => {
            let _ = notes.try_send(Note::About(a));
            None
        }
        Ok(Some(Frame::Relay(relay::Body::Happened(h)))) => {
            if let Some(what) = named(who, h.what()) {
                let _ = notes.try_send(Note::Happened(what, h.on));
            }
            None
        }
        // From before the two were parted.
        Ok(_) => None,
        Err(_) => Some(Parted::Over(match who {
            Who::Viewer => "the viewer said something odd".to_owned(),
            Who::Device => "the device said something odd".to_owned(),
        })),
    }
}

/// Passes one side's sealed frames on to the other until either is lost.
async fn pass_on(
    who: Who,
    from: &mut SplitStream<WebSocket>,
    to: &mut SplitSink<WebSocket, Message>,
    epoch: u32,
    count: &AtomicU64,
    notes: &mpsc::Sender<Note>,
) -> Parted {
    let other = match who {
        Who::Viewer => Who::Device,
        Who::Device => Who::Viewer,
    };
    let mut ping = Instant::now() + HEARTBEAT_EVERY;
    let mut silent = Instant::now() + SILENCE_LIMIT;
    loop {
        let message = tokio::select! {
            message = from.next() => {
                match message {
                    Some(Ok(Message::Binary(f))) if Frame::sealed_epoch(&f).is_some() => {
                        if Frame::sealed_epoch(&f) != Some(epoch) {
                            continue;
                        }
                        count.fetch_add(f.len() as u64, Ordering::Relaxed);
                        Message::Binary(f)
                    }
                    message => {
                        if let Some(parted) = heard(who, message, notes) {
                            return parted;
                        }
                        silent = Instant::now() + SILENCE_LIMIT;
                        continue;
                    }
                }
            }
            () = sleep_until(ping) => {
                ping = Instant::now() + HEARTBEAT_EVERY;
                frame(Ping {})
            }
            () = sleep_until(silent) => return Parted::Lost(who),
        };
        match timeout(SILENCE_LIMIT, to.send(message)).await {
            Ok(Ok(())) => {}
            _ => return Parted::Lost(other),
        }
        // While that waited this side could not be heard.
        silent = Instant::now() + SILENCE_LIMIT;
    }
}

/// Whether a session may go on.
struct Watch {
    remote: Remote,
    device: DeviceId,
    company: CompanyId,
    user: UserId,
}

impl Watch {
    /// Resolves with the reason once it may not.
    async fn until_over(&self) -> String {
        let mut events = self.remote.agents.subscribe();
        let agents = self.remote.agents.clone();
        let closing = agents.closing();
        tokio::pin!(closing);
        let mut look = Instant::now() + LOOK_EVERY;
        loop {
            tokio::select! {
                () = sleep_until(look) => {}
                event = events.recv() => match event {
                    Ok(e) if e.device_id != self.device => continue,
                    Ok(e) => match e.change {
                        DeviceChange::Removed => return "the device was archived".to_owned(),
                        // Its policy or its company may be another.
                        DeviceChange::Updated(_) => {}
                        _ => continue,
                    },
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => return "the server stopped".to_owned(),
                },
                () = &mut closing => return "the server stopped".to_owned(),
            }
            // A failure of the database changes nothing.
            match self.look().await {
                Ok(Some(reason)) => return reason,
                Ok(None) => {}
                Err(e) => {
                    tracing::error!(error = %e, "looking whether a remote session may go on failed");
                }
            }
            look = Instant::now() + LOOK_EVERY;
        }
    }

    /// Why it may not go on. The session at the browser is not asked for: it
    /// ends when nobody uses the browser, which is not this.
    async fn look(&self) -> Result<Option<String>, db::Error> {
        let mut conn = self.remote.pool.acquire().await?;
        let lost = || Some("the user may not use remote desktop any more".to_owned());
        let Some((user, access)) = db::users::access(&mut conn, self.user).await? else {
            return Ok(lost());
        };
        let actor = Actor {
            user_id: user.id,
            role: user.role,
            access: &access,
        };
        let company = Resource::Company(self.company);
        if authz::authorize(&actor, Action::RemoteConnect, company).is_err() {
            return Ok(lost());
        }
        let device = db::devices::get(&mut *conn, self.device).await?;
        if device.archived_at.is_some() || device.company_id != self.company {
            return Ok(Some("the device was archived or moved".to_owned()));
        }
        Ok(turned_off(&mut conn, self.device)
            .await?
            .map(|policy| format!("the policy {policy} has Remote Access off")))
    }
}
