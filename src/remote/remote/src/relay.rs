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
    net::IpAddr,
    sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    time::Duration,
};

use authz::{Action, Actor, Resource};
use axum::extract::ws::{Message, WebSocket};
use db::remote_sessions::Happened;
use futures_util::{
    SinkExt, StreamExt,
    stream::{SplitSink, SplitStream},
};
use http::agents::{Agents, DeviceChange, DeviceEvent, RemoteUser, short};
use model::{AgentKind, CompanyId, Device, DeviceId, RemoteSessionId, User, UserId};
use serde_json::json;
use signing::{Command, PublicKey, Purpose, SessionKey};
use tokio::{
    sync::{broadcast, mpsc},
    task::JoinHandle,
    time::{Instant, sleep_until, timeout},
};
use wire::{
    COMMAND_GOOD_FOR, HANDSHAKE_LIMIT, HEARTBEAT_EVERY, Message as _, OpenRemoteSession,
    RemoteTicket, SILENCE_LIMIT,
    remote::{
        About, Apart, AtDevice, Codec, DeviceKey, Ended, Frame, Joined, Permission, Ping, Relay,
        Restart, RestartOrder, RestartRefused, Restarting, SessionOrder, Side as LacksH264,
        ViewerWelcome, What, permission::Answer, relay,
    },
};

use crate::{
    Remote,
    sessions::{
        Arrived, Event, TOO_OLD_TO_ASK, at_device, audit, cannot_ask, frame, next_relay, secret,
        turned_off,
    },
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
            by_person: false,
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

/// Why the two are no longer joined, or no longer apart.
enum Parted {
    Lost(Who),
    /// The device restarts.
    Restarting,
    /// The device that restarted is online.
    Returned,
    Event(Event),
    Over(String),
}

/// What is dealt with while the two stay joined.
enum Aside {
    /// The viewer wants the device restarted, in safe mode or not.
    Restart(bool),
    /// The device does not, for this reason.
    Refused(String),
}

#[derive(Default)]
struct Counts {
    to_viewer: AtomicU64,
    to_device: AtomicU64,
}

/// A device that restarts for the session.
struct Returning {
    /// What it was asked for: safe mode or not.
    safe_mode: bool,
    asked: Instant,
    /// When it is not waited for any longer; `None` until it has said that it
    /// does.
    by: Option<Instant>,
    events: broadcast::Receiver<DeviceEvent>,
}

/// What is written down about a session while it goes on.
enum Note {
    About(About),
    Happened(Box<Happened>),
    /// Whether the device is awaited.
    Waits(bool),
    /// What became of asking whoever is at the device.
    Permission(Permission),
}

/// Neither side may fill the database: so much is written down of a session,
/// and so many of its files.
const NOTES: usize = 1000;
const FILES: usize = 100_000;
/// So many at a time.
const TOGETHER: usize = 500;
/// For what is not written yet when a session is over.
const LAST_NOTES: Duration = Duration::from_secs(30);

/// Takes what is to be written down, without holding anybody up.
struct Notes {
    to: mpsc::UnboundedSender<Note>,
    left: AtomicUsize,
    files_left: AtomicUsize,
    /// The device says that somebody there ended the session.
    by_person: AtomicBool,
}

impl Notes {
    fn new(to: mpsc::UnboundedSender<Note>) -> Self {
        Self {
            to,
            left: NOTES.into(),
            files_left: FILES.into(),
            by_person: AtomicBool::new(false),
        }
    }

    fn add(&self, note: Note) {
        let left = match &note {
            Note::Happened(h) if h.what == "file" => &self.files_left,
            _ => &self.left,
        };
        let one = |n: usize| n.checked_sub(1);
        if left
            .try_update(Ordering::Relaxed, Ordering::Relaxed, one)
            .is_ok()
        {
            let _ = self.to.send(note);
        }
    }

    fn used(&self, what: &'static str) {
        self.add(Note::Happened(Box::new(Happened {
            what,
            ..Happened::default()
        })));
    }
}

/// Whose session it is, for its records.
#[derive(Clone, Copy)]
pub struct Whose {
    pub id: RemoteSessionId,
    pub device: DeviceId,
    pub company: CompanyId,
    pub user: UserId,
    pub ip: Option<IpAddr>,
}

impl Whose {
    /// Files that went in or out of a client.
    async fn moved(
        &self,
        conn: &mut db::PgConnection,
        t: &db::remote_sessions::Transfer,
    ) -> Result<(), db::Error> {
        let detail = json!({
            "session": self.id, "to_device": t.to_device, "folder": t.folder, "files": t.files,
            "bytes": t.size, "failed": t.failed, "ended": t.ended,
        });
        let entry = audit(
            Some(self.user),
            self.company,
            self.ip,
            "remote.transfer",
            self.device,
            detail,
        );
        db::audit::record(conn, &entry).await.map(drop)
    }

    async fn happened(&self, conn: &mut db::PgConnection, h: &Happened) -> Result<(), db::Error> {
        if !db::remote_sessions::happened(&mut *conn, self.id, h).await? {
            return Ok(());
        }
        match (h.what, h.transfer) {
            ("transfer", Some(transfer)) => {
                let t = db::remote_sessions::transfer(&mut *conn, self.id, transfer).await?;
                self.moved(conn, &t).await
            }
            ("credentials_stored", _) => {
                db::remote_credentials::stored(conn, self.device, self.user).await
            }
            ("credentials_forgotten", _) => {
                db::remote_credentials::forgotten(conn, self.device, self.user).await
            }
            _ => Ok(()),
        }
    }

    /// Notes that it is over, and how the transfers ended that were cut off.
    pub async fn over(
        &self,
        pool: &db::PgPool,
        outcome: &db::remote_sessions::Outcome,
    ) -> Result<(), db::Error> {
        let mut tx = pool.begin().await?;
        for t in db::remote_sessions::end_transfers(&mut *tx, self.id).await? {
            self.moved(&mut tx, &t).await?;
        }
        db::remote_sessions::ended(&mut *tx, self.id, outcome).await?;
        tx.commit().await?;
        Ok(())
    }
}

/// Writes the notes down, in their order and without holding anybody up.
async fn write_down(remote: Remote, whose: Whose, mut notes: mpsc::UnboundedReceiver<Note>) {
    let mut some = Vec::new();
    while notes.recv_many(&mut some, TOGETHER).await > 0 {
        // One that cannot be written does not take the others with it.
        if write(&remote, whose, &some).await.is_err() {
            for one in some.chunks(1) {
                if let Err(e) = write(&remote, whose, one).await {
                    tracing::error!(error = %e, "noting something about a remote session failed");
                }
            }
        }
        some.clear();
    }
}

async fn write(remote: &Remote, whose: Whose, notes: &[Note]) -> Result<(), db::Error> {
    let mut tx = remote.pool.begin().await?;
    for note in notes {
        match note {
            Note::About(a) => {
                let codec = match a.codec() {
                    Codec::H264 => "h264",
                    Codec::Tiles => "tiles",
                    Codec::Plain => "plain",
                    Codec::Unspecified => "",
                };
                let (encoder, capture) = (short(&a.encoder, 200), short(&a.capture, 200));
                let lacks = match a.lacks_h264() {
                    LacksH264::Device => "device",
                    LacksH264::Viewer => "viewer",
                    LacksH264::Unspecified => "",
                };
                let about = db::remote_sessions::About {
                    codec,
                    encoder: &encoder,
                    capture: &capture,
                    lacks_h264: lacks,
                };
                db::remote_sessions::about(&mut *tx, whose.id, &about).await?;
            }
            Note::Waits(waits) => {
                db::remote_sessions::waiting(&mut *tx, whose.id, *waits).await?;
            }
            Note::Happened(h) => whose.happened(&mut tx, h).await?,
            Note::Permission(p) => {
                let person = short(&p.person, 200);
                let answer = match p.answer() {
                    Answer::Unspecified => {
                        db::remote_sessions::asked(&mut *tx, whose.id, &person).await?;
                        continue;
                    }
                    Answer::Allowed => "allowed",
                    Answer::Denied => "denied",
                    Answer::Unanswered => "unanswered",
                };
                if !db::remote_sessions::answered(&mut *tx, whose.id, &person, answer).await? {
                    let again = Happened {
                        what: "permission",
                        on: Some(p.allowed),
                        ..Happened::default()
                    };
                    whose.happened(&mut tx, &again).await?;
                }
            }
        }
    }
    tx.commit().await?;
    Ok(())
}

/// As the database has it: what does not fit was not true.
fn count(n: u64) -> Option<i64> {
    Some(i64::try_from(n).unwrap_or(i64::MAX))
}

/// What a side says that happened, if it may say so.
fn told(who: Who, said: &wire::remote::Happened) -> Option<Happened> {
    let what = named(who, said.what())?;
    let mut happened = Happened {
        what,
        on: said.on,
        ..Happened::default()
    };
    match (said.what(), &said.file, &said.transfer) {
        (What::Printed, ..) => happened.pages = i32::try_from(said.pages).ok(),
        (What::File, Some(file), _) => {
            happened.to_device = Some(file.to_device);
            happened.path = Some(short(&file.path, LONGEST_PATH));
            happened.size = count(file.size);
            happened.sha256 = (file.sha256.len() == 32).then(|| file.sha256.clone());
            // Which numbers they are does not matter.
            happened.transfer = Some(file.transfer.cast_signed());
            happened.file_index = Some(file.index.cast_signed());
        }
        (What::Transfer, _, Some(transfer)) => {
            happened.to_device = Some(transfer.to_device);
            happened.path = Some(short(&transfer.folder, LONGEST_PATH));
            happened.size = count(transfer.bytes);
            happened.files = count(transfer.files);
            happened.failed = count(transfer.failed);
            happened.ended = Some(short(&transfer.ended, 300));
            happened.transfer = Some(transfer.transfer.cast_signed());
        }
        (What::File | What::Transfer, ..) => return None,
        _ => {}
    }
    Some(happened)
}

/// In characters: more than a person reads, and Windows has longer ones.
const LONGEST_PATH: usize = 4000;

/// What this side may say it was, by its name in the database.
fn named(who: Who, what: What) -> Option<&'static str> {
    Some(match (who, what) {
        (Who::Viewer, What::SuspendInput) => "suspend_input",
        (Who::Device, What::BlockInput) => "block_input",
        (Who::Device, What::BlankScreens) => "blank_screens",
        (Who::Device, What::StayAwake) => "stay_awake",
        (Who::Device, What::ShareClipboard) => "share_clipboard",
        (Who::Device, What::SecureAttention) => "secure_attention",
        (Who::Device, What::LockScreen) => "lock_screen",
        (Who::Device, What::TypeClipboard) => "type_clipboard",
        (Who::Device, What::Printing) => "printing",
        (Who::Device, What::Printed) => "printed",
        (Who::Device, What::Sound) => "sound",
        (Who::Device, What::ShareScreen) => "share_screen",
        (Who::Device, What::File) => "file",
        (Who::Device, What::Transfer) => "transfer",
        (Who::Device, What::CredentialsStored) => "credentials_stored",
        (Who::Device, What::CredentialsSent) => "credentials_sent",
        (Who::Device, What::CredentialsForgotten) => "credentials_forgotten",
        (Who::Viewer, What::Screenshot) => "screenshot",
        _ => return None,
    })
}

/// A device for whoever looks at it in a viewer.
struct Shown {
    host_name: String,
    friendly_name: String,
    company: String,
    site: String,
    operating_system: String,
    page: String,
}

impl From<&Device> for Shown {
    fn from(device: &Device) -> Self {
        let facts = &device.facts;
        Self {
            host_name: facts.host_name.clone(),
            friendly_name: device.friendly_name.clone(),
            company: device.company_name.clone(),
            site: device.site_name.clone(),
            operating_system: format!("{} {}", facts.os_name, facts.os_version)
                .trim()
                .to_owned(),
            page: format!("/devices/{}", device.short_id),
        }
    }
}

pub struct Session {
    remote: Remote,
    whose: Whose,
    id: RemoteSessionId,
    device: DeviceId,
    /// What people see of it.
    shown: Shown,
    company: CompanyId,
    user: UserId,
    user_name: String,
    /// Where the viewer is.
    ip: Option<IpAddr>,
    viewer: Option<Side>,
    on_device: Option<Side>,
    /// The viewer's half of the exchange: it is signed, so it stays.
    viewer_key: Vec<u8>,
    /// The device's half, which stays, too.
    device_key: Option<DeviceKey>,
    epoch: u32,
    /// How often the device was restarted.
    restarts: u32,
    returning: Option<Returning>,
    counts: Counts,
    notes: Notes,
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
    pub fn new(
        remote: &Remote,
        id: RemoteSessionId,
        device: &Device,
        user: &User,
        ip: Option<IpAddr>,
    ) -> Self {
        let whose = Whose {
            id,
            device: device.id,
            company: device.company_id,
            user: user.id,
            ip,
        };
        let (notes, noted) = mpsc::unbounded_channel();
        Self {
            notes: Notes::new(notes),
            whose,
            writer: Some(tokio::spawn(write_down(remote.clone(), whose, noted))),
            remote: remote.clone(),
            id,
            device: device.id,
            shown: device.into(),
            company: device.company_id,
            user: user.id,
            user_name: format!("{} {}", user.first_name, user.last_name)
                .trim()
                .to_owned(),
            ip: None,
            restarts: 0,
            returning: None,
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
        let by_person = self.notes.by_person.load(Ordering::Relaxed);
        // What was said last is written before it is over.
        self.notes = Notes::new(mpsc::unbounded_channel().0);
        if let Some(writer) = self.writer.take()
            && timeout(LAST_NOTES, writer).await.is_err()
        {
            tracing::error!(id = %self.id, "not all of a remote session was written down");
        }
        let outcome = db::remote_sessions::Outcome {
            bytes_to_viewer: self.counts.to_viewer.load(Ordering::Relaxed).cast_signed(),
            bytes_to_device: self.counts.to_device.load(Ordering::Relaxed).cast_signed(),
            reason,
            by_person,
        };
        if let Err(e) = self.whose.over(&self.remote.pool, &outcome).await {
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
                Parted::Restarting => {
                    let Some(returning) = &mut self.returning else {
                        continue;
                    };
                    until = Instant::now() + self.remote.limits.restart;
                    returning.by = Some(until);
                    let what = if returning.safe_mode {
                        "restart_safe_mode"
                    } else {
                        "restart"
                    };
                    self.notes.used(what);
                    self.notes.add(Note::Waits(true));
                    // It closes this one, and comes back with another.
                    self.on_device = None;
                    self.tell_viewer(Restarting {}).await;
                }
                Parted::Returned => {
                    self.restarts += 1;
                    if let Err(reason) = self.call_device().await {
                        // It was there for a moment only, and will be again.
                        tracing::debug!(id = %self.id, reason, "the device is not back yet");
                    }
                }
                Parted::Lost(who) => {
                    let was_joined = self.viewer.is_some() && self.on_device.is_some();
                    let (lost, other) = match who {
                        Who::Viewer => (&mut self.viewer, &mut self.on_device),
                        Who::Device => (&mut self.on_device, &mut self.viewer),
                    };
                    *lost = None;
                    if who == Who::Device {
                        // It did not say that it restarts.
                        self.returning.take_if(|r| r.by.is_none());
                    }
                    // Losing the other as well does not give the first more
                    // time.
                    if was_joined {
                        until = Instant::now() + self.remote.limits.away;
                    }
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
                    if let Err(reason) = self.device_arrived(*socket, &mut until).await {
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

    async fn tell_viewer(&mut self, message: impl Into<Relay>) {
        if let Some(viewer) = &mut self.viewer
            && !viewer.say(frame(message)).await
        {
            self.viewer = None;
            self.note_viewer();
        }
    }

    fn asker(&self) -> Asker {
        Asker {
            remote: self.remote.clone(),
            id: self.id,
            device: self.device,
            company: self.company,
            user: self.user,
            ip: self.ip,
        }
    }

    /// A viewer is here. The first has the device called; one that comes back
    /// must have the key it had.
    async fn viewer_arrived(
        &mut self,
        Arrived { socket, key, ip }: Arrived,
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
        self.ip = ip;
        let failed = |e: &dyn std::fmt::Display| {
            tracing::error!(error = %e, "a remote session cannot start");
            "the server failed".to_owned()
        };
        let secret = secret().map_err(|e| failed(&e))?;
        let credentials = db::devices::credentials(&self.remote.pool, self.device)
            .await
            .map_err(|e| failed(&e))?
            .ok_or("the device is gone")?;
        let may_restart = self.asker().may_restart().await.map_err(|e| failed(&e))?;
        let mut viewer = Side::from(socket);
        let welcome = ViewerWelcome {
            session_id: self.id.to_string(),
            secret: secret.clone().into_bytes(),
            device_id: self.device.to_string(),
            device_name: self.shown.friendly_name.clone(),
            device_key: credentials.public_key,
            may_restart,
            host_name: self.shown.host_name.clone(),
            company: self.shown.company.clone(),
            site: self.shown.site.clone(),
            operating_system: self.shown.operating_system.clone(),
            page: self.shown.page.clone(),
        };
        if let Some(open) = self.remote.sessions.open().get_mut(&self.id) {
            open.secret = Some(signing::sha256(secret.as_bytes()));
        }
        let mut there = viewer.say(frame(welcome)).await;
        if let Some(key) = &self.device_key {
            there &= viewer.say(frame(key.clone())).await;
        }
        if self.returning.as_ref().is_some_and(|r| r.by.is_some()) {
            there &= viewer.say(frame(Restarting {})).await;
        }
        // The one before is closed by being dropped.
        self.viewer = there.then_some(viewer);
        self.note_viewer();
        if first {
            *until = Instant::now() + ANSWER_LIMIT;
            self.call_device().await?;
        }
        Ok(())
    }

    /// What the order says of asking and telling whoever is at the device. As
    /// the policy is now, and never to an agent that would not ask.
    async fn at_device(&self) -> Result<Option<AtDevice>, String> {
        let read = async {
            let mut conn = self.remote.pool.acquire().await?;
            let says = at_device(&mut conn, self.device).await?;
            let cannot = cannot_ask(&mut conn, self.device, says.as_ref()).await?;
            Ok::<_, db::Error>((says, cannot))
        };
        match read.await {
            Ok((_, true)) => Err(TOO_OLD_TO_ASK.to_owned()),
            Ok((says, false)) => Ok(says),
            Err(e) => {
                tracing::error!(error = %e, "a remote session cannot start");
                Err("the server failed".to_owned())
            }
        }
    }

    /// Sends the device its order.
    async fn call_device(&self) -> Result<(), String> {
        let at_device = self.at_device().await?;
        let expires_at = self
            .remote
            .agents
            .until(self.device, AgentKind::Remote, COMMAND_GOOD_FOR)
            .ok_or("the device went offline")?;
        let order = SessionOrder {
            viewer_key: self.viewer_key.clone(),
            restarts: self.restarts,
            user_id: self.user.to_string(),
            user_name: self.user_name.clone(),
            at_device,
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
    async fn device_arrived(
        &mut self,
        mut socket: WebSocket,
        until: &mut Instant,
    ) -> Result<(), String> {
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
        // One that restarted has forgotten the key it had.
        let returned = self.returning.as_ref().is_some_and(|r| r.by.is_some());
        let known = self.device_key.as_ref().is_some_and(|k| k.key == key.key);
        if !(good && (known || returned || self.device_key.is_none())) {
            Side::from(socket).finish("the key is not signed by this device");
            return Err("the device's key for the session was not its own".to_owned());
        }
        if !known {
            self.tell_viewer(key.clone()).await;
        }
        if returned {
            self.returning = None;
            // For a viewer that was lost meanwhile.
            *until = Instant::now() + self.remote.limits.away;
            self.notes.add(Note::Waits(false));
            self.notes.used("returned");
        }
        self.device_key = Some(key);
        self.on_device = Some(socket.into());
        Ok(())
    }

    /// Passes on what both say, until something happens.
    async fn joined(&mut self, inbox: &mut mpsc::UnboundedReceiver<Event>) -> Parted {
        self.epoch += 1;
        let epoch = self.epoch;
        let asker = self.asker();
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
        // Of ours, among what is passed on.
        let (aside, mut asides) = mpsc::unbounded_channel();
        let (for_device, mut ours) = mpsc::unbounded_channel();
        let way = Way {
            from: Who::Viewer,
            epoch,
            count: &self.counts.to_device,
            asides: &aside,
            notes: &self.notes,
        };
        let to_device = pass_on(way, &mut viewer.from, &mut device.to, &mut ours);
        let (for_viewer, mut ours) = mpsc::unbounded_channel();
        let way = Way {
            from: Who::Device,
            epoch,
            count: &self.counts.to_viewer,
            asides: &aside,
            notes: &self.notes,
        };
        let to_viewer = pass_on(way, &mut device.from, &mut viewer.to, &mut ours);
        tokio::pin!(to_device, to_viewer);
        loop {
            let aside = tokio::select! {
                parted = &mut to_device => return parted,
                parted = &mut to_viewer => return parted,
                event = inbox.recv() => return match event {
                    Some(event) => Parted::Event(event),
                    None => Parted::Over("it was given up".to_owned()),
                },
                Some(aside) = asides.recv() => aside,
            };
            let reason = match aside {
                Aside::Restart(safe_mode) => {
                    let mut asked = self.returning.iter().map(|r| r.asked);
                    if asked.any(|at| at.elapsed() < ANSWER_LIMIT) {
                        continue;
                    }
                    let events = asker.remote.agents.subscribe();
                    match asker.order_restart(safe_mode).await {
                        Ok(restart) => {
                            self.returning = Some(Returning {
                                safe_mode,
                                asked: Instant::now(),
                                by: None,
                                events,
                            });
                            let _ = for_device.send(frame(restart));
                            continue;
                        }
                        Err(reason) => reason,
                    }
                }
                Aside::Refused(reason) => {
                    if self.returning.take().is_none() {
                        continue;
                    }
                    reason
                }
            };
            let _ = for_viewer.send(frame(RestartRefused { reason }));
        }
    }

    /// Waits for whoever is not there, and keeps the other.
    async fn apart(
        &mut self,
        inbox: &mut mpsc::UnboundedReceiver<Event>,
        until: Instant,
    ) -> Parted {
        let returning = self.returning.as_mut().filter(|r| r.by.is_some());
        let waiting = match (&self.viewer, &self.on_device) {
            _ if returning.is_some() => "the device did not return",
            (None, _) if self.viewer_key.is_empty() => "the viewer did not connect",
            (_, None) if self.device_key.is_none() => "the device did not answer",
            (None, None) => "both sides were gone",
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
            parted = listen => parted,
            () = is_back(returning, &self.remote.agents, self.device) => Parted::Returned,
            () = sleep_until(until) => Parted::Over(waiting.to_owned()),
        }
    }
}

/// Whoever sits at the viewer, asking for a restart.
struct Asker {
    remote: Remote,
    id: RemoteSessionId,
    device: DeviceId,
    company: CompanyId,
    user: UserId,
    ip: Option<IpAddr>,
}

impl Asker {
    /// Whether the user may restart this device now.
    async fn may_restart(&self) -> Result<bool, db::Error> {
        let mut conn = self.remote.pool.acquire().await?;
        let Some((user, access)) = db::users::access(&mut conn, self.user).await? else {
            return Ok(false);
        };
        let actor = Actor {
            user_id: user.id,
            role: user.role,
            access: &access,
        };
        let company = Resource::Company(self.company);
        Ok([Action::RemoteConnect, Action::DeviceRestart]
            .into_iter()
            .all(|action| authz::authorize(&actor, action, company).is_ok()))
    }

    /// The order to restart; why there is none, for people.
    async fn order_restart(&self, safe_mode: bool) -> Result<Restart, String> {
        let failed = |e: &dyn std::fmt::Display| {
            tracing::error!(error = %e, "a device cannot be restarted");
            "the server failed".to_owned()
        };
        if !self.may_restart().await.map_err(|e| failed(&e))? {
            return Err("you do not have the permission to restart devices".to_owned());
        }
        let expires_at = self
            .remote
            .agents
            .until(self.device, AgentKind::Remote, COMMAND_GOOD_FOR)
            .ok_or("it is offline")?;
        let id = secret().map_err(|e| failed(&e))?;
        // As ids are: short, and of letters that a file name may have.
        let id = signing::sha256(id.as_bytes())[..16]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let order = RestartOrder {
            id: id.clone(),
            session_id: self.id.to_string(),
            safe_mode,
        }
        .encode_to_vec();
        let signature = self.remote.command_keys.sign(&Command {
            purpose: Purpose::Restart,
            device_id: &self.device.to_string(),
            id: &id,
            expires_at,
            content: &order,
        });
        let detail = json!({ "session": self.id, "safe_mode": safe_mode });
        let entry = audit(
            Some(self.user),
            self.company,
            self.ip,
            "remote.restart",
            self.device,
            detail,
        );
        db::audit::record(&self.remote.pool, &entry)
            .await
            .map_err(|e| failed(&e))?;
        Ok(Restart {
            expires_at,
            signature,
            order,
        })
    }
}

/// Resolves when a device that restarts has its remote agent online again;
/// never if there is none.
async fn is_back(returning: Option<&mut Returning>, agents: &Agents, device: DeviceId) {
    let Some(returning) = returning else {
        return std::future::pending().await;
    };
    loop {
        match returning.events.recv().await {
            Ok(e) if e.device_id == device => {
                if let DeviceChange::Status {
                    agent: AgentKind::Remote,
                    online: true,
                    ..
                } = e.change
                {
                    return;
                }
            }
            Ok(_) => {}
            // It may have been among what was missed.
            Err(broadcast::error::RecvError::Lagged(_)) => {
                if agents.is_online(device, AgentKind::Remote) {
                    return;
                }
            }
            Err(broadcast::error::RecvError::Closed) => return std::future::pending().await,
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

/// Whether a message is about a restart, before it is done.
fn aside(who: Who, message: Option<&Result<Message, axum::Error>>) -> Option<Aside> {
    let Some(Ok(Message::Binary(frame))) = message else {
        return None;
    };
    match (who, Frame::read(frame.clone())) {
        (Who::Viewer, Ok(Some(Frame::Relay(relay::Body::RestartWanted(r))))) => {
            Some(Aside::Restart(r.safe_mode))
        }
        (Who::Device, Ok(Some(Frame::Relay(relay::Body::RestartRefused(r))))) => {
            Some(Aside::Refused(short(&r.reason, 300)))
        }
        _ => None,
    }
}

/// What a message that is not for the other side means; `None`: nothing.
fn heard(who: Who, message: Option<Result<Message, axum::Error>>, notes: &Notes) -> Option<Parted> {
    let frame = match message {
        Some(Ok(Message::Binary(frame))) => frame,
        Some(Ok(Message::Ping(_) | Message::Pong(_))) => return None,
        _ => return Some(Parted::Lost(who)),
    };
    match Frame::read(frame) {
        Ok(Some(Frame::Relay(relay::Body::Ended(e)))) => {
            if who == Who::Device && e.by_person {
                notes.by_person.store(true, Ordering::Relaxed);
            }
            Some(Parted::Over(said(&e.reason)))
        }
        Ok(Some(Frame::Relay(relay::Body::Permission(p)))) if who == Who::Device => {
            notes.add(Note::Permission(p));
            None
        }
        Ok(Some(Frame::Relay(relay::Body::About(a)))) if who == Who::Device => {
            notes.add(Note::About(a));
            None
        }
        Ok(Some(Frame::Relay(relay::Body::Restarting(_)))) if who == Who::Device => {
            Some(Parted::Restarting)
        }
        Ok(Some(Frame::Relay(relay::Body::Happened(h)))) => {
            if let Some(happened) = told(who, &h) {
                notes.add(Note::Happened(Box::new(happened)));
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

/// One direction of a session whose sides are joined.
struct Way<'a> {
    from: Who,
    epoch: u32,
    count: &'a AtomicU64,
    asides: &'a mpsc::UnboundedSender<Aside>,
    notes: &'a Notes,
}

/// Passes one side's sealed frames on to the other until either is lost.
async fn pass_on(
    way: Way<'_>,
    from: &mut SplitStream<WebSocket>,
    to: &mut SplitSink<WebSocket, Message>,
    ours: &mut mpsc::UnboundedReceiver<Message>,
) -> Parted {
    let Way {
        from: who,
        epoch,
        count,
        asides,
        notes,
    } = way;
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
                        if let Some(aside) = aside(who, message.as_ref()) {
                            let _ = asides.send(aside);
                        } else if let Some(parted) = heard(who, message, notes) {
                            return parted;
                        }
                        silent = Instant::now() + SILENCE_LIMIT;
                        continue;
                    }
                }
            }
            Some(message) = ours.recv() => message,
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
