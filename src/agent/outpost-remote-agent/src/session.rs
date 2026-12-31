// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! One session on the service's side: its connection, its keys, and the helper
//! that does the work.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        mpsc as blocking,
    },
    thread,
    time::Duration,
};

use link::{
    Identity,
    remote::{Receiver, Sender, connect_device},
};
use session::{
    bulk::Item,
    channel::{Agreed, Half, Opener, Sealer, Side},
    line::Line,
    timing::now_us,
};
use signing::{Command, Purpose, SessionKey};
use tokio::{
    sync::{Notify, mpsc, watch},
    task::spawn_blocking,
    time::{Instant, MissedTickBehavior, interval, sleep, sleep_until, timeout},
};
use wire::{
    HEARTBEAT_EVERY, Message, Policy, RemoteTicket,
    remote::{
        AWAY_LIMIT, About, CredentialsState, DeviceKey, DeviceMessage, Ended, Frame, Happened,
        LogonSession, LogonSessions, NoPicture, Notice, Permission, Ping, Relay, Restart,
        RestartOrder, RestartRefused, Restarting, SessionOrder, SetSwitch, ShareStarted,
        StartStream, Switch, SwitchState, Switches, Time, ToldAtDevice, ViewerMessage, What,
        at_device_told, blob_part, device_message, relay, viewer_message,
    },
};

use crate::{
    abilities::Known,
    at_device::NOTICE,
    consent::{Consent, Person, Stand},
    credentials::{Credentials, wipe},
    orders::{Seen, allowed},
    pipe,
    printing::Printing,
    records::Records,
    stage::{Helper, Stage},
    transfers::{Files, notes_in},
};

pub const TURNED_OFF: &str = "this device's policy has Remote Access off";
/// How often the console is looked at.
const LOOK_EVERY: Duration = Duration::from_millis(250);
/// How often all of the device's logon sessions are.
const LIST_EVERY: Duration = Duration::from_secs(1);
/// Before a helper that ended is started again.
const HELP_AGAIN: Duration = Duration::from_millis(300);
/// Between tries to connect again.
const TRY_EVERY: Duration = Duration::from_secs(1);
const GOODBYE: Duration = Duration::from_secs(2);
/// While somebody is asked, the viewer says this.
const WAITS: &str = "Waiting for the person at the device to allow this";

pub struct Session {
    pub identity: PathBuf,
    pub version: String,
    pub policy: watch::Receiver<Option<Policy>>,
    pub revoked: watch::Receiver<bool>,
    /// Another session takes its place.
    pub stopped: watch::Receiver<bool>,
    pub stage: Arc<dyn Stage>,
    /// The directory for what the agent has to remember.
    pub state: PathBuf,
    pub seen: Seen,
    pub ticket: RemoteTicket,
    pub order: SessionOrder,
}

/// What the connection's writing half is told.
pub enum Say {
    /// The two are joined: seal with this from now on.
    Joined(Sealer),
    /// The other side is gone for now.
    Apart,
    /// Sealed, before any picture.
    Now(DeviceMessage),
    /// What the device can do, as far as it is known.
    Abilities,
    /// How the switches are, as one of them that is not a helper's has changed.
    Switches,
    /// Whether the device restarts now; if not, why.
    Restarts(Result<(), String>),
}

/// How a connection ended.
enum End {
    Lost,
    /// With a reason if the server does not know yet.
    Over(Option<String>),
}

impl Session {
    pub async fn run(self) {
        let id = self.ticket.session_id.clone();
        tracing::info!(id, "a remote session begins");
        let (policy, mut revoked, mut stopped) = (
            self.policy.clone(),
            self.revoked.clone(),
            self.stopped.clone(),
        );
        if let Err(error) = self.hold(policy, &mut revoked, &mut stopped).await {
            tracing::warn!(id, error, "a remote session failed");
        }
        tracing::info!(id, "a remote session ended");
    }

    async fn hold(
        self,
        mut policy: watch::Receiver<Option<Policy>>,
        revoked: &mut watch::Receiver<bool>,
        stopped: &mut watch::Receiver<bool>,
    ) -> Result<(), String> {
        let identity = Identity::load(&self.identity).map_err(|e| e.to_string())?;
        let half = Half::generate().map_err(|e| e.to_string())?;
        let public = half.public();
        let mut agreed = half
            .agree(
                Side::Device,
                &self.ticket.session_id,
                &self.order.viewer_key,
            )
            .map_err(|e| e.to_string())?;
        let key = DeviceKey {
            key: public.to_vec(),
            signature: SessionKey {
                session_id: &self.ticket.session_id,
                viewer: &self.order.viewer_key,
                device: &public,
            }
            .sign(&identity.key)
            .to_vec(),
        };
        drop(identity);
        let this = Arc::new(self);

        let (output, mut shown) = mpsc::channel(8);
        let consent = Arc::new(Consent::new(
            this.order.at_device.clone(),
            &this.order.user_name,
            &this.ticket.session_id,
            this.order.restarts,
            &this.state,
        ));
        let helpers = Helpers::new(this.stage.clone(), output, consent.clone());
        let (line, records) = (Arc::new(Line::default()), Arc::new(Records::default()));
        let files = Files::new(
            line.clone(),
            records.clone(),
            this.stage.clone(),
            this.seen.clone(),
            notes_in(&this.state),
            this.ticket.session_id.clone(),
        );
        let printing = Printing::new(
            this.stage.clone(),
            &this.state,
            line.clone(),
            records.clone(),
        );
        let credentials = Credentials::new(this.stage.clone(), &this.state, &this.order.user_id);
        let parts = Parts {
            credentials: Arc::new(credentials),
            helpers,
            line,
            records,
            files,
            printing,
            consent,
            known: Arc::default(),
        };
        parts.look();
        let helpers = &parts.helpers;
        let connected = async {
            let mut until = Instant::now() + AWAY_LIMIT;
            loop {
                let connecting = connect_device(&this.identity, &this.version, this.ticket.clone());
                match connecting.await {
                    Ok((mut to, from)) => {
                        if to.send(Relay::from(key.clone()).to_frame()).await.is_ok() {
                            let ended = talk(
                                &this,
                                &parts,
                                &mut agreed,
                                &mut shown,
                                to,
                                from,
                                &mut policy,
                            );
                            if let End::Over(_) = ended.await {
                                return;
                            }
                            until = Instant::now() + AWAY_LIMIT;
                        }
                        parts.line.behind.apart();
                        helpers.pause();
                    }
                    Err(e) => tracing::warn!(error = %e, "cannot connect for a session"),
                }
                if Instant::now() > until {
                    return;
                }
                sleep(TRY_EVERY).await;
            }
        };
        tokio::select! {
            () = connected => {}
            () = helpers.keep_one() => {}
            Ok(_) = revoked.wait_for(|r| *r) => {}
            // Also when the agent that began it is no longer there.
            _ = stopped.wait_for(|s| *s) => {}
        }
        drop(helpers.now().take());
        helpers.leave().await;
        if !this.seen.is_restarting() {
            parts.consent.forget();
            if let Some(notice) = parts.consent.last_notice() {
                tokio::spawn(goodbye(this.stage.clone(), notice));
            }
        }
        let (files, printing) = (parts.files, parts.printing);
        let _ = spawn_blocking(move || {
            drop(printing);
            drop(files);
        })
        .await;
        Ok(())
    }
}

impl Session {
    /// Restarts the device if the server has signed that, once.
    fn restart(&self, restart: &Restart) -> Result<(), String> {
        let order = RestartOrder::decode(&*restart.order).map_err(|e| e.to_string())?;
        let identity = Identity::load(&self.identity).map_err(|e| e.to_string())?;
        let key = identity
            .command_key
            .ok_or("this device does not know the server's command key")?;
        let now = link::clock_ms() / 1000;
        Command {
            purpose: Purpose::Restart,
            device_id: &identity.device_id,
            id: &order.id,
            expires_at: restart.expires_at,
            content: &restart.order,
        }
        .verify(&key, &restart.signature, now)
        .map_err(|e| e.to_string())?;
        if order.session_id != self.ticket.session_id {
            return Err("it is for another session".into());
        }
        self.seen.note(&order.id, restart.expires_at, now)?;
        tracing::info!(safe_mode = order.safe_mode, "the device restarts");
        self.stage.restart(order.safe_mode, &self.state)?;
        self.seen.restarts();
        Ok(())
    }
}

/// Tells whoever is at the device that the session is over: by a helper of its
/// own, as the session's has ended with it.
async fn goodbye(stage: Arc<dyn Stage>, notice: ToldAtDevice) {
    let started = spawn_blocking(move || {
        let mut helper = stage.start(stage.console()?, 0, 0).ok()?;
        pipe::write(&mut helper.to, &ViewerMessage::from(notice)).ok()?;
        // What it could do is nobody's to know.
        thread::spawn(move || while pipe::read::<DeviceMessage>(&mut helper.from).is_ok() {});
        Some((helper.to, helper.guard))
    });
    let helper = started.await;
    sleep(NOTICE).await;
    drop(helper);
}

/// Carries both directions until the connection is lost or the session over.
async fn talk(
    session: &Arc<Session>,
    parts: &Parts,
    agreed: &mut Agreed,
    shown: &mut mpsc::Receiver<DeviceMessage>,
    mut to: Sender,
    mut from: Receiver,
    policy: &mut watch::Receiver<Option<Policy>>,
) -> End {
    let Parts {
        helpers,
        line,
        records,
        printing,
        known,
        consent,
        ..
    } = parts;
    let (say, mut said) = mpsc::unbounded_channel();
    line.begin(move |message| {
        let _ = say.send(message);
    });
    records.again();
    // The viewer knows what this device can do.
    let greeted = AtomicBool::new(false);
    let mut permission = consent.permission();
    // The server is told anew on each connection.
    permission.mark_changed();
    let write = async {
        let mut sealer: Option<Sealer> = None;
        let mut ping = Instant::now() + HEARTBEAT_EVERY;
        // Before the session may begin only the time goes out, and that it is
        // waited.
        let mut begins = consent.begins();
        let mut begun = *begins.borrow_and_update();
        loop {
            let frame = tokio::select! {
                biased;
                Ok(()) = begins.changed(), if !begun => {
                    begun = *begins.borrow_and_update();
                    continue;
                }
                next = said.recv() => match next {
                    Some(Say::Joined(s)) => {
                        // What was meant for before is of no use now.
                        while let Ok(message) = shown.try_recv() {
                            if helpers.is_from_before(&message) {
                                continue;
                            }
                            match message.body {
                                Some(device_message::Body::ShareEnded(_)) => helpers.shares(None),
                                Some(device_message::Body::Abilities(a)) => known.helper(a),
                                _ => {}
                            }
                        }
                        sealer = Some(s);
                        continue;
                    }
                    Some(Say::Apart) => {
                        sealer = None;
                        continue;
                    }
                    Some(Say::Now(message)) if !begun && !is_harmless(&message) => continue,
                    Some(Say::Abilities | Say::Switches) if !begun => continue,
                    Some(Say::Now(message)) => match sealer.as_mut().map(|s| s.seal(&message)) {
                        Some(Ok(frame)) => frame,
                        Some(Err(e)) => return End::Over(Some(e.to_string())),
                        None => continue,
                    },
                    Some(Say::Abilities) => {
                        let Some(all) = known.all() else { continue };
                        match sealer.as_mut().map(|s| s.seal(&DeviceMessage::from(all))) {
                            Some(Ok(frame)) => frame,
                            Some(Err(e)) => return End::Over(Some(e.to_string())),
                            None => continue,
                        }
                    }
                    Some(Say::Switches) => {
                        // Before a helper has said how its own are, this goes
                        // with that.
                        let last = helpers.last_switches().clone();
                        let Some(mut switches) = last else { continue };
                        switches.states.push(printing.state());
                        match sealer.as_mut().map(|s| s.seal(&DeviceMessage::from(switches))) {
                            Some(Ok(frame)) => frame,
                            Some(Err(e)) => return End::Over(Some(e.to_string())),
                            None => continue,
                        }
                    }
                    // The connection is closed at once: Windows ends it soon.
                    Some(Say::Restarts(Ok(()))) => {
                        let _ = to.send(Relay::from(Restarting {}).to_frame()).await;
                        return End::Over(None);
                    }
                    Some(Say::Restarts(Err(reason))) => {
                        Relay::from(RestartRefused { reason }).to_frame()
                    }
                    None => return End::Lost,
                },
                seen = line.next_seen(), if sealer.is_some() && begun => {
                    match sealer.as_mut().map(|s| s.seal(&DeviceMessage::from(seen))) {
                        Some(Ok(frame)) => frame,
                        Some(Err(e)) => return End::Over(Some(e.to_string())),
                        None => continue,
                    }
                }
                Some(mut message) = shown.recv() => {
                    if helpers.is_from_before(&message) {
                        continue;
                    }
                    // What was copied has its turn behind the pictures.
                    let message = match message.body.take() {
                        Some(device_message::Body::ClipboardPart(part)) if begun => {
                            line.behind.send([Item::Clipboard(part)]);
                            continue;
                        }
                        Some(device_message::Body::Abilities(said)) => {
                            known.helper(said);
                            line.say(Say::Abilities);
                            continue;
                        }
                        Some(device_message::Body::BlobPart(part)) if begun => {
                            line.behind.send([Item::Blob(part)]);
                            continue;
                        }
                        _ if !begun => continue,
                        body => {
                            message.body = body;
                            &mut message
                        }
                    };
                    for relay in helpers.for_the_record(message) {
                        if to.send(relay.to_frame()).await.is_err() {
                            return End::Lost;
                        }
                    }
                    helpers.passed(message);
                    if let Some(device_message::Body::Switches(switches)) = &mut message.body {
                        switches.states.push(printing.state());
                    }
                    match sealer.as_mut().map(|s| s.seal(message)) {
                        Some(Ok(frame)) => frame,
                        Some(Err(e)) => return End::Over(Some(e.to_string())),
                        None => continue,
                    }
                }
                () = sleep_until(ping) => {
                    ping = Instant::now() + HEARTBEAT_EVERY;
                    Relay::from(Ping {}).to_frame()
                }
                Ok(()) = permission.changed() => {
                    let Some(said) = permission.borrow_and_update().clone() else { continue };
                    Relay::from(said).to_frame()
                }
                happened = records.next() => Relay::from(happened).to_frame(),
                item = line.next_item(), if sealer.is_some() && begun => {
                    match sealer.as_mut().map(|s| s.seal(&item.from_device())) {
                        Some(Ok(frame)) => frame,
                        Some(Err(e)) => return End::Over(Some(e.to_string())),
                        None => continue,
                    }
                }
            };
            if to.send(frame).await.is_err() {
                return End::Lost;
            }
        }
    };
    let read = async {
        let mut opener: Option<Opener> = None;
        loop {
            let Ok(frame) = from.next().await else {
                return End::Lost;
            };
            match Frame::read(frame) {
                Ok(Some(Frame::Relay(body))) => match body {
                    relay::Body::Joined(j) => match agreed.enter(j.epoch) {
                        Ok((sealer, o)) => {
                            if opener.replace(o).is_some() {
                                // Nobody has said that the one before is gone.
                                helpers.pause();
                            }
                            greeted.store(false, Ordering::Relaxed);
                            line.joined();
                            line.say(Say::Joined(sealer));
                        }
                        Err(e) => return End::Over(Some(e.to_string())),
                    },
                    relay::Body::Apart(_) => {
                        opener = None;
                        line.behind.apart();
                        line.say(Say::Apart);
                        helpers.pause();
                    }
                    relay::Body::Restart(_) if !consent.has_begun() => {
                        let why = "nobody has allowed the session yet";
                        line.say(Say::Restarts(Err(why.into())));
                    }
                    relay::Body::Restart(restart) => {
                        let (session, line) = (session.clone(), line.clone());
                        spawn_blocking(move || {
                            let done = session.restart(&restart);
                            if let Err(reason) = &done {
                                tracing::warn!(reason, "the device is not restarted");
                            }
                            line.say(Say::Restarts(done));
                        });
                    }
                    relay::Body::Ended(e) => {
                        tracing::info!(reason = e.reason, "the server ended the session");
                        return End::Over(None);
                    }
                    _ => {}
                },
                Ok(Some(Frame::Sealed(epoch, sealed))) => {
                    let Some(opener) = opener.as_mut().filter(|o| o.epoch() == epoch) else {
                        continue;
                    };
                    let opened = opener.open(sealed).map_err(|e| e.to_string());
                    let message =
                        opened.and_then(|m| ViewerMessage::decode(m).map_err(|e| e.to_string()));
                    match message {
                        Ok(message) if consent.has_begun() => heard(parts, message, &greeted),
                        Ok(message) => heard_early(parts, message),
                        Err(e) => return End::Over(Some(e)),
                    }
                }
                Ok(None) => {}
                Err(_) => return End::Over(Some("the server said something odd".into())),
            }
        }
    };
    // What the viewer wanted to see before it might, it still does. And it is
    // told whenever somebody is asked.
    let settle = async {
        let (mut begins, mut asking) = (consent.begins(), consent.asking());
        let mut waited = !*begins.borrow_and_update();
        loop {
            if *asking.borrow_and_update() {
                line.say(Say::Now(waits()));
            }
            if waited && *begins.borrow_and_update() {
                waited = false;
                let start = helpers.start().clone();
                if let Some(start) = start {
                    greet(parts, &start, &greeted);
                    helpers.look.notify_one();
                }
            }
            let changed = tokio::select! {
                changed = begins.changed() => changed,
                changed = asking.changed() => changed,
            };
            if changed.is_err() {
                return std::future::pending::<End>().await;
            }
        }
    };
    let mut over = consent.is_over();
    let end = tokio::select! {
        biased;
        Ok(over) = async { over.wait_for(Option::is_some).await.map(|o| o.clone()) } => {
            End::Over(over.map(|o| o.reason))
        }
        end = write => end,
        end = settle => end,
        end = read => end,
        Ok(_) = policy.wait_for(|p| !allowed(p.as_ref())) => End::Over(Some(TURNED_OFF.into())),
    };
    if let End::Over(Some(reason)) = &end {
        let ended = Ended {
            reason: reason.clone(),
            by_person: consent
                .is_over()
                .borrow()
                .as_ref()
                .is_some_and(|o| o.by_person),
        };
        // Before that it learns what was answered.
        let said = permission_said(consent);
        for relay in said.into_iter().map(Relay::from) {
            let _ = timeout(GOODBYE, to.send(relay.to_frame())).await;
        }
        let _ = timeout(GOODBYE, to.send(Relay::from(ended).to_frame())).await;
    }
    to.close().await;
    if matches!(end, End::Over(_)) {
        // Closing with something unread would take back what was said last.
        let _ = timeout(GOODBYE, async { while from.next().await.is_ok() {} }).await;
    }
    end
}

/// How it was answered, if anybody was asked.
fn permission_said(consent: &Consent) -> Option<Permission> {
    consent.permission().borrow().clone()
}

/// What a session works with, whatever becomes of its connection.
struct Parts {
    credentials: Arc<Credentials>,
    helpers: Helpers,
    line: Arc<Line<Say>>,
    records: Arc<Records>,
    files: Files,
    printing: Printing,
    /// Whether it may begin, and what whoever is there is told.
    consent: Arc<Consent>,
    /// What the device can do.
    known: Arc<Known>,
}

impl Parts {
    /// Finds out what the service knows of what the device can do.
    fn look(&self) {
        let (known, stage) = (self.known.clone(), self.helpers.stage.clone());
        let line = self.line.clone();
        spawn_blocking(move || {
            known.look(&*stage);
            line.say(Say::Abilities);
        });
    }

    /// Does something with the technician's stored credentials, and says how
    /// they are then.
    fn credentials(
        &self,
        act: impl FnOnce(&Credentials) -> Result<Option<What>, String> + Send + 'static,
    ) {
        let (credentials, line) = (self.credentials.clone(), self.line.clone());
        let records = self.records.clone();
        spawn_blocking(move || {
            let trouble = match act(&credentials) {
                Ok(what) => {
                    if let Some(what) = what {
                        records.add(Happened {
                            what: what.into(),
                            ..Happened::default()
                        });
                    }
                    String::new()
                }
                Err(why) => why,
            };
            let state = CredentialsState {
                stored: credentials.are_stored(),
                trouble,
            };
            line.say(Say::Now(state.into()));
        });
    }

    /// For the server's record.
    fn used(&self, what: What) {
        self.records.add(Happened {
            what: what.into(),
            ..Happened::default()
        });
    }
}

/// What a viewer may learn before anybody has allowed the session.
fn is_harmless(message: &DeviceMessage) -> bool {
    use device_message::Body;
    matches!(&message.body, Some(Body::Time(_) | Body::NoPicture(_)))
}

fn waits() -> DeviceMessage {
    NoPicture {
        reason: WAITS.into(),
        asked: true,
        over: false,
    }
    .into()
}

fn answer_time(line: &Line<Say>, asked_us: i64) {
    let time = Time {
        asked_us,
        answered_us: now_us(),
    };
    line.say(Say::Now(time.into()));
}

/// Before the session may begin only what the viewer wants to see is noted;
/// all else it says is as if it had not.
fn heard_early(parts: &Parts, message: ViewerMessage) {
    use viewer_message::Body;
    match message.body {
        Some(Body::TimeAsked(t)) => answer_time(&parts.line, t.asked_us),
        Some(Body::StartStream(start)) => {
            *parts.helpers.start() = Some(start);
            if *parts.consent.asking().borrow() {
                parts.line.say(Say::Now(waits()));
            }
        }
        Some(Body::StoreCredentials(mut given) | Body::SignIn(mut given)) => wipe(&mut given),
        _ => {}
    }
}

/// The viewer is there, for the first time on this connection.
fn greet(parts: &Parts, start: &StartStream, greeted: &AtomicBool) {
    if start.counts_bulk && !greeted.swap(true, Ordering::Relaxed) {
        parts.line.say(Say::Abilities);
        parts.credentials(|_| Ok(None));
        parts.line.behind.counted();
        parts.printing.viewed();
    }
}

fn heard(parts: &Parts, message: ViewerMessage, greeted: &AtomicBool) {
    use viewer_message::Body;
    let Parts {
        helpers,
        line,
        files,
        printing,
        ..
    } = parts;
    let receipt = line.taken.receipt(message.bulk_bytes());
    match message.body {
        Some(Body::TimeAsked(t)) => answer_time(line, t.asked_us),
        Some(Body::SecureAttention(asked)) => {
            parts.used(What::SecureAttention);
            if helpers.stage.attention_is_keys() {
                helpers.tell(asked.into());
                return;
            }
            let (stage, line) = (helpers.stage.clone(), line.clone());
            spawn_blocking(move || {
                if let Err(reason) = stage.secure_attention() {
                    tracing::warn!(reason, "Ctrl+Alt+Del was not sent");
                    let text = format!("Ctrl+Alt+Del was not sent: {reason}.");
                    line.say(Say::Now(Notice { text }.into()));
                }
            });
        }
        Some(Body::LockScreen(asked)) => {
            parts.used(What::LockScreen);
            if helpers.stage.lock_is_keys() {
                helpers.tell(asked.into());
                return;
            }
            let (stage, line) = (helpers.stage.clone(), line.clone());
            spawn_blocking(move || {
                if let Err(reason) = stage.lock_screen() {
                    tracing::warn!(reason, "the screen was not locked");
                    let text = format!("The screen was not locked: {reason}.");
                    line.say(Say::Now(Notice { text }.into()));
                }
            });
        }
        Some(Body::BulkSeen(seen)) => line.behind.seen(seen.bytes, now_us()),
        Some(
            body @ (Body::ListFolder(_)
            | Body::StartTransfer(_)
            | Body::FileBegin(_)
            | Body::FilePiece(_)
            | Body::FileEnd(_)
            | Body::AllSent(_)
            | Body::FileOutcome(_)
            | Body::StopTransfer(_)
            | Body::Decide(_)),
        ) => files.heard(body, receipt),
        Some(Body::StoreCredentials(given)) => parts.credentials(move |c| {
            c.store(given)?;
            Ok(Some(What::CredentialsStored))
        }),
        Some(Body::ForgetCredentials(_)) => parts.credentials(|c| {
            c.forget()?;
            Ok(Some(What::CredentialsForgotten))
        }),
        Some(Body::SendCredentials(_)) => {
            let helper = helpers
                .now()
                .as_ref()
                .filter(|c| c.is_open)
                .map(|c| c.tell.clone());
            parts.credentials(move |c| {
                let body = Some(Body::SignIn(c.open()?));
                let told = helper.and_then(|h| h.send(ViewerMessage { body }).ok());
                told.ok_or("the device's screen is not shown")?;
                Ok(Some(What::CredentialsSent))
            });
        }
        Some(Body::ShareStarted(started)) => {
            let started = ShareStarted {
                by: parts.consent.who().to_owned(),
                ..started
            };
            helpers.shares(Some(started.clone()));
            helpers.tell(started.into());
        }
        Some(Body::ShareStopped(stopped)) => {
            helpers.shares(None);
            helpers.tell(stopped.into());
        }
        Some(Body::SetSwitch(set)) if set.switch() == Switch::Printing => printing.set(set.on),
        Some(Body::PrintedArrived(printed)) => printing.arrived(printed.number),
        // Not a viewer's to say.
        Some(Body::SignIn(mut given)) => wipe(&mut given),
        Some(Body::ToldAtDevice(_)) => {}
        // An empty message has a meaning of its own between us and the helper.
        None => {}
        Some(body) => {
            if let Body::StartStream(start) = &body {
                greet(parts, start, greeted);
                *helpers.start() = Some(start.clone());
                let session = start.windows_session;
                helpers.wanted.store(session, Ordering::Relaxed);
                helpers.look.notify_one();
            }
            if let Body::SetSwitch(set) = &body {
                helpers.switches().wanted.insert(set.switch(), set.on);
            }
            if let Body::TypeText(_) = &body {
                parts.used(What::TypeClipboard);
            }
            helpers.tell(ViewerMessage { body: Some(body) });
        }
    }
}

/// For a helper that is replaced to end.
const LAST_WORDS: Duration = Duration::from_secs(2);

struct Current {
    session: u32,
    tell: blocking::Sender<ViewerMessage>,
    /// What the viewer says is for it: nobody there is still to allow that.
    is_open: bool,
    _guard: Box<dyn Send>,
}

/// What the viewer wants switched on or off, for the next helper, what is on,
/// and what of it the server is yet to know.
#[derive(Default)]
struct Switched {
    wanted: BTreeMap<Switch, bool>,
    on: BTreeSet<Switch>,
    happened: Vec<Happened>,
    /// The technician's screen, while it is shown here.
    shared: Option<ShareStarted>,
}

impl Switched {
    /// The helper has said how they are.
    fn confirmed(&mut self, states: &[SwitchState]) {
        for state in states {
            let switch = state.switch();
            if !state.ended.is_empty() {
                // It is over, also for the next helper.
                self.wanted.insert(switch, false);
            }
            let changed = if state.on {
                self.on.insert(switch)
            } else {
                self.on.remove(&switch)
            };
            let what = match switch {
                Switch::BlockInput => What::BlockInput,
                Switch::BlankScreens => What::BlankScreens,
                Switch::StayAwake => What::StayAwake,
                Switch::ShareClipboard => What::ShareClipboard,
                Switch::Printing => What::Printing,
                Switch::Sound => What::Sound,
                Switch::Unspecified => continue,
            };
            if changed {
                self.happened.push(Happened {
                    what: what.into(),
                    on: Some(state.on),
                    ..Happened::default()
                });
            }
        }
    }
}

/// The session's helper: always one, in the logon session the viewer chose, or
/// wherever the console is.
struct Helpers {
    stage: Arc<dyn Stage>,
    output: mpsc::Sender<DeviceMessage>,
    consent: Arc<Consent>,
    current: Mutex<Option<Current>>,
    /// What the viewer wants to see, for the next helper.
    start: Mutex<Option<StartStream>>,
    /// The logon session the viewer chose; 0: the console's.
    wanted: AtomicU32,
    /// The viewer or whoever is at the device said something: look at once.
    look: Arc<Notify>,
    /// The logon session that was made visible for this, to be left again.
    entered: Mutex<Option<u32>>,
    switches: Mutex<Switched>,
    /// As the helper said last.
    last_switches: Mutex<Option<Switches>>,
    /// The number of the last frame of which anything was sent, and how many
    /// were given up.
    sent: AtomicU64,
    dropped: AtomicU64,
    /// How often the helper was told to pause and has not yet said that it has:
    /// what it shows until then is not for a viewer that is back already.
    pausing: AtomicU32,
}

impl Helpers {
    fn new(
        stage: Arc<dyn Stage>,
        output: mpsc::Sender<DeviceMessage>,
        consent: Arc<Consent>,
    ) -> Self {
        Self {
            stage,
            output,
            consent,
            current: Mutex::new(None),
            start: Mutex::new(None),
            wanted: AtomicU32::new(0),
            look: Arc::default(),
            entered: Mutex::new(None),
            switches: Mutex::default(),
            last_switches: Mutex::default(),
            sent: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            pausing: AtomicU32::new(0),
        }
    }

    fn now(&self) -> MutexGuard<'_, Option<Current>> {
        self.current.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn start(&self) -> MutexGuard<'_, Option<StartStream>> {
        self.start.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn tell(&self, message: ViewerMessage) {
        if let Some(helper) = self.now().as_ref().filter(|h| h.is_open) {
            // One that has ended is replaced soon.
            let _ = helper.tell.send(message);
        }
    }

    /// Nobody is watching for now.
    fn pause(&self) {
        *self.start() = None;
        if let Some(helper) = self.now().as_ref().filter(|h| h.is_open) {
            self.pausing.fetch_add(1, Ordering::Relaxed);
            let _ = helper.tell.send(ViewerMessage { body: None });
        }
    }

    /// Whether the helper said this before it had paused. A picture of which
    /// the viewer gets only the end would end the session.
    fn is_from_before(&self, message: &DeviceMessage) -> bool {
        use device_message::Body;
        match &message.body {
            Some(Body::Paused(_)) => {
                let less = |n: u32| n.checked_sub(1);
                let _ = self
                    .pausing
                    .try_update(Ordering::Relaxed, Ordering::Relaxed, less);
                true
            }
            Some(
                Body::Displays(_)
                | Body::StreamStarted(_)
                | Body::FramePart(_)
                | Body::CursorShape(_)
                | Body::CursorMoved(_)
                | Body::Preview(_),
            ) => self.pausing.load(Ordering::Relaxed) > 0,
            Some(Body::BlobPart(part)) => {
                part.kind() == blob_part::Kind::Screenshot
                    && self.pausing.load(Ordering::Relaxed) > 0
            }
            _ => false,
        }
    }

    /// The technician's screen is shown here from now on, or not any more.
    fn shares(&self, now: Option<ShareStarted>) {
        let mut switched = self.switches();
        let on = now.is_some();
        let was = std::mem::replace(&mut switched.shared, now);
        if was.is_some() != on {
            switched.happened.push(Happened {
                what: What::ShareScreen.into(),
                on: Some(on),
                ..Happened::default()
            });
        }
    }

    fn switches(&self) -> MutexGuard<'_, Switched> {
        self.switches.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn last_switches(&self) -> MutexGuard<'_, Option<Switches>> {
        self.last_switches.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// What the server is told beside a message to the viewer, which it cannot
    /// read.
    fn for_the_record(&self, message: &DeviceMessage) -> Vec<Relay> {
        let mut relays = Vec::new();
        match &message.body {
            Some(device_message::Body::StreamStarted(s)) => relays.push(
                About {
                    encoder: s.encoder.clone(),
                    capture: s.capture.clone(),
                    codec: s.codec,
                    lacks_h264: s.lacks_h264,
                }
                .into(),
            ),
            Some(device_message::Body::Switches(s)) => {
                self.switches().confirmed(&s.states);
                let mut last = s.clone();
                for state in &mut last.states {
                    // Said once.
                    state.ended.clear();
                }
                *self.last_switches() = Some(last);
            }
            Some(device_message::Body::ShareEnded(_)) => self.shares(None),
            _ => {}
        }
        let happened = std::mem::take(&mut self.switches().happened);
        relays.extend(happened.into_iter().map(Relay::from));
        relays
    }

    /// Notes what goes to the viewer, and when it did.
    fn passed(&self, message: &mut DeviceMessage) {
        if let Some(device_message::Body::FramePart(part)) = &mut message.body {
            self.sent.store(part.number, Ordering::Relaxed);
            if let Some(times) = &mut part.times {
                self.dropped.store(times.dropped, Ordering::Relaxed);
                times.sent_us = now_us();
            }
        }
    }

    /// Tells the viewer, if there is room. Only for what is said again if not.
    fn say(&self, message: impl Into<DeviceMessage>) -> bool {
        self.output.try_send(message.into()).is_ok()
    }

    async fn list(&self) -> Vec<LogonSession> {
        let stage = self.stage.clone();
        let listed = spawn_blocking(move || stage.sessions()).await;
        listed.unwrap_or_default()
    }

    /// Leaves the logon session that was made visible, if there is one.
    async fn leave(&self) {
        let entered = self
            .entered
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        if let Some(session) = entered {
            let stage = self.stage.clone();
            let _ = spawn_blocking(move || stage.leave(session)).await;
        }
    }

    /// The logon session to show now: the chosen one, which can be shown after
    /// this, or else the console's.
    async fn place(&self, all: &[LogonSession]) -> Option<u32> {
        let wanted = self.wanted.load(Ordering::Relaxed);
        let entered = *self.entered.lock().unwrap_or_else(|p| p.into_inner());
        if entered.is_some_and(|e| e != wanted) && wanted != 0 {
            self.leave().await;
        }
        if wanted == 0 || all.is_empty() {
            return self.stage.console();
        }
        let trouble = match all.iter().find(|s| s.id == wanted) {
            None => "That logon session has ended.".to_owned(),
            Some(s) if !s.unavailable.is_empty() => s.unavailable.clone(),
            Some(s) if s.active || s.console => return Some(wanted),
            Some(_) => {
                let stage = self.stage.clone();
                let entering = spawn_blocking(move || stage.enter(wanted)).await;
                match entering.unwrap_or_else(|e| Err(e.to_string())) {
                    Ok(()) => {
                        let mut entered = self.entered.lock().unwrap_or_else(|p| p.into_inner());
                        *entered = Some(wanted);
                        return Some(wanted);
                    }
                    Err(e) => format!("That logon session cannot be shown: {e}."),
                }
            }
        };
        // Unless something else was chosen meanwhile.
        let _ = self
            .wanted
            .compare_exchange(wanted, 0, Ordering::Relaxed, Ordering::Relaxed);
        // Said once, so it waits for room.
        let _ = self.output.send(Notice { text: trouble }.into()).await;
        self.stage.console()
    }

    /// Keeps one running, and moves it when another logon session is chosen or
    /// the console changes hands.
    async fn keep_one(&self) {
        let (ended, mut end) = mpsc::unbounded_channel::<u64>();
        let mut look = interval(LOOK_EVERY);
        look.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut generation = 0;
        let mut again = Instant::now();
        let mut failures = VecDeque::new();
        // The logon sessions there are, when that was, and what the viewer
        // knows of them.
        let mut all = Vec::new();
        let mut listed: Option<Instant> = None;
        let mut told: Option<LogonSessions> = None;
        // How it stood when which helper was told so.
        let mut stood = (0, Stand::Closed);
        loop {
            tokio::select! {
                _ = look.tick() => {}
                () = self.look.notified() => {
                    // It may be another viewer's connection.
                    (listed, told) = (None, None);
                }
                Some(which) = end.recv() => {
                    if which != generation {
                        continue;
                    }
                    tracing::info!("the helper has ended");
                    self.now().take();
                    again = Instant::now() + HELP_AGAIN;
                    // One that keeps failing is not started all the time.
                    failures.push_back(Instant::now());
                    failures.retain(|f| f.elapsed() < Duration::from_secs(20));
                    if failures.len() > 8 {
                        again += Duration::from_secs(3);
                    }
                }
            }
            if listed.is_none_or(|at| at.elapsed() >= LIST_EVERY) {
                all = self.list().await;
                listed = Some(Instant::now());
            }
            let Some(session) = self.place(&all).await else {
                continue;
            };
            let stand = self.stand(session).await;
            match stand {
                Stand::Open | Stand::Asks => {}
                // Whoever holds the session ends it.
                Stand::Over | Stand::Closed => {
                    self.now().take();
                    continue;
                }
                Stand::Elsewhere => {
                    self.now().take();
                    self.wanted.store(0, Ordering::Relaxed);
                    self.leave().await;
                    let text = "That logon session is not shown: nobody there allowed it.".into();
                    let _ = self.output.send(Notice { text }.into()).await;
                    self.look.notify_one();
                    continue;
                }
            }
            let running = self.now().as_ref().map(|c| c.session);
            if self.consent.has_begun() && self.start().is_some() {
                let now = LogonSessions {
                    sessions: all.clone(),
                    shown: session,
                };
                if told.as_ref() != Some(&now) && self.say(now.clone()) {
                    told = Some(now);
                }
            }
            if running == Some(session) {
                // Or it is settled now whether it may be shown.
                if stood != (generation, stand) {
                    self.brief(stand);
                    stood = (generation, stand);
                }
                continue;
            }
            if Instant::now() < again {
                continue;
            }
            if running.is_some() {
                tracing::info!(session, "another logon session is shown");
                // The one before has said all it will before the next begins:
                // pictures of both in pieces could not be put together.
                drop(self.now().take());
                let last = async { while end.recv().await.is_some_and(|w| w != generation) {} };
                if timeout(LAST_WORDS, last).await.is_err() {
                    tracing::warn!("the helper before does not end");
                }
            }
            generation += 1;
            let (sent, dropped) = (
                self.sent.load(Ordering::Relaxed),
                self.dropped.load(Ordering::Relaxed),
            );
            match self.stage.start(session, sent, dropped) {
                Ok(helper) => {
                    self.take(helper, session, generation, ended.clone());
                    self.brief(stand);
                    stood = (generation, stand);
                }
                Err(error) => {
                    tracing::warn!(%error, "cannot start a helper");
                    again = Instant::now() + HELP_AGAIN;
                }
            }
        }
    }

    /// Whether this logon session may be shown now.
    async fn stand(&self, session: u32) -> Stand {
        let chose = self.wanted.load(Ordering::Relaxed) == session;
        let person = if self.consent.wonders(session) {
            let stage = self.stage.clone();
            spawn_blocking(move || stage.person(session)).await
        } else {
            Ok(Person::default())
        };
        let person = person.unwrap_or_default();
        self.consent.stand(session, chose, || person)
    }

    /// Tells the helper what it is there for: to ask whoever is there, or to
    /// show the screen.
    fn brief(&self, stand: Stand) {
        let mut current = self.now();
        let Some(helper) = &mut *current else { return };
        if stand == Stand::Asks {
            helper.is_open = false;
            if let Some(question) = self.consent.question() {
                let _ = helper.tell.send(question.into());
            }
            return;
        }
        helper.is_open = true;
        let _ = helper.tell.send(self.consent.present().into());
        if let Some(notice) = self.consent.first_notice() {
            let _ = helper.tell.send(notice.into());
        }
        // What was switched on or off before stays so, and is confirmed again.
        for (switch, on) in &self.switches().wanted {
            let set = SetSwitch {
                switch: (*switch).into(),
                on: *on,
            };
            let _ = helper.tell.send(set.into());
        }
        if let Some(start) = self.start().clone() {
            let _ = helper.tell.send(start.into());
        }
        if let Some(shared) = self.switches().shared.clone() {
            let again = true;
            let _ = helper.tell.send(ShareStarted { again, ..shared }.into());
        }
    }

    fn take(
        &self,
        mut helper: Helper,
        session: u32,
        generation: u64,
        ended: mpsc::UnboundedSender<u64>,
    ) {
        let (tell, told) = blocking::channel::<ViewerMessage>();
        thread::spawn(move || {
            while let Ok(message) = told.recv() {
                if pipe::write(&mut helper.to, &message).is_err() {
                    return;
                }
            }
        });
        let (output, stage) = (self.output.clone(), self.stage.clone());
        let (consent, look) = (self.consent.clone(), self.look.clone());
        thread::spawn(move || {
            while let Ok(message) = pipe::read::<DeviceMessage>(&mut helper.from) {
                match &message.body {
                    // Nobody else's to know.
                    Some(device_message::Body::RestoreToken(said)) => {
                        stage.remember(session, &said.token);
                        continue;
                    }
                    Some(device_message::Body::AtDeviceTold(told)) => {
                        match told.what {
                            Some(at_device_told::What::Allowed(allowed)) => {
                                consent.answered(allowed);
                            }
                            Some(at_device_told::What::Ended(true)) => consent.ended(),
                            _ => {}
                        }
                        look.notify_one();
                        continue;
                    }
                    Some(device_message::Body::Abilities(_)) => {}
                    // One that asks has nothing else to say to a viewer.
                    _ if !consent.is_open() => continue,
                    _ => {}
                }
                if output.blocking_send(message).is_err() {
                    return;
                }
            }
            let _ = ended.send(generation);
        });
        let mut current = self.now();
        // This one was not told to pause.
        self.pausing.store(0, Ordering::Relaxed);
        *current = Some(Current {
            session,
            tell,
            // It is told what matters by `brief`, and all else after that.
            is_open: false,
            _guard: helper.guard,
        });
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use signing::Key;

    use super::*;
    use crate::{
        Desk,
        kit::{Held, Pretend},
        stage::InProcess,
    };

    fn stage() -> InProcess {
        InProcess::new(Arc::new(Pretend {
            desk: Desk::of(&[]),
            input: input::Recorder::default(),
            held: Held::default(),
            clipboard: input::clipboard::Pretend::default(),
            ..Pretend::default()
        }))
    }

    /// Nobody is asked.
    fn open() -> Arc<Consent> {
        let state = std::env::temp_dir();
        Arc::new(Consent::new(None, "Alex", "one", 0, &state))
    }

    #[test]
    fn pictures_from_before_a_pause_are_left_out() {
        let helpers = Helpers::new(Arc::new(stage()), mpsc::channel(1).0, open());
        let (tell, told) = blocking::channel();
        *helpers.current.lock().unwrap() = Some(Current {
            session: 1,
            tell,
            is_open: true,
            _guard: Box::new(()),
        });
        let part = DeviceMessage::from(wire::remote::FramePart::default());
        let notice = DeviceMessage::from(Notice::default());
        let paused = DeviceMessage::from(wire::remote::Paused {});
        assert!(!helpers.is_from_before(&part));
        // The viewer was gone twice before the helper had paused once.
        helpers.pause();
        helpers.pause();
        assert_eq!(told.try_iter().count(), 2);
        for _ in 0..2 {
            assert!(helpers.is_from_before(&part));
            assert!(!helpers.is_from_before(&notice));
            assert!(helpers.is_from_before(&paused));
        }
        assert!(!helpers.is_from_before(&part));
        // One that is not asked for changes nothing.
        assert!(helpers.is_from_before(&paused));
        assert!(!helpers.is_from_before(&part));
    }

    #[tokio::test]
    async fn a_notice_waits_for_room() {
        let (output, mut shown) = mpsc::channel(1);
        let helpers = Helpers::new(Arc::new(stage()), output, open());
        assert!(helpers.say(Notice {
            text: "full".into()
        }));
        helpers.wanted.store(7, Ordering::Relaxed);
        let there = [LogonSession {
            id: 1,
            ..LogonSession::default()
        }];
        let heard = async {
            tokio::task::yield_now().await;
            [shown.recv().await, shown.recv().await]
        };
        let (_, heard) = tokio::join!(helpers.place(&there), heard);
        let gone = Notice {
            text: "That logon session has ended.".into(),
        };
        assert_eq!(heard[1], Some(gone.into()));
    }

    #[test]
    fn only_what_the_server_signed_for_this_restarts_it_and_once() {
        let state = tempfile::tempdir().unwrap();
        let (server, stage) = (Key::generate().unwrap(), stage());
        let identity = state.path().join("device.toml");
        Identity {
            server_url: "https://outpost.example.com".into(),
            device_id: "this".into(),
            key: Key::generate().unwrap(),
            command_key: Some(server.public()),
        }
        .save(&identity)
        .unwrap();
        let session = || Session {
            identity: identity.clone(),
            version: "1.0.0".into(),
            policy: watch::Sender::new(None).subscribe(),
            revoked: watch::Sender::new(false).subscribe(),
            stopped: watch::Sender::new(false).subscribe(),
            stage: Arc::new(stage.clone()),
            state: state.path().to_owned(),
            seen: Seen::load(state.path().join("remote-sessions.json")),
            ticket: RemoteTicket {
                session_id: "one".into(),
                ..RemoteTicket::default()
            },
            order: SessionOrder::default(),
        };
        let now = link::clock_ms() / 1000;
        let order = |key: &Key, purpose, device_id, session_id: &str, expires_at| {
            let order = RestartOrder {
                id: "0a".into(),
                session_id: session_id.into(),
                safe_mode: true,
            }
            .encode_to_vec();
            let signature = Command {
                purpose,
                device_id,
                id: "0a",
                expires_at,
                content: &order,
            }
            .sign(key)
            .to_vec();
            Restart {
                expires_at,
                signature,
                order,
            }
        };
        let (good, soon) = (Purpose::Restart, now + 30);
        let another = Key::generate().unwrap();
        for bad in [
            order(&another, good, "this", "one", soon),
            order(&server, Purpose::RemoteSession, "this", "one", soon),
            order(&server, good, "other", "one", soon),
            order(&server, good, "this", "two", soon),
            order(&server, good, "this", "one", now - 3600),
            Restart {
                expires_at: soon + 1,
                ..order(&server, good, "this", "one", soon)
            },
        ] {
            assert!(session().restart(&bad).is_err());
        }
        assert!(stage.restarts().asked.is_empty());
        let restart = order(&server, good, "this", "one", soon);
        session().restart(&restart).unwrap();
        // Nor does it do so again after the restart.
        let again = session().restart(&restart);
        assert_eq!(again.unwrap_err(), "it was used before");
        assert_eq!(stage.restarts().asked, [true]);
    }
}
