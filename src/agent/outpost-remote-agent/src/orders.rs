// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Taking orders for sessions: only what the server signed, for this device,
//! and each once.

use std::{
    collections::HashMap,
    fs,
    io::ErrorKind,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

use agent::{Monitor, Sessions};
use link::{Identity, Outbox};
use signing::{Command, Purpose};
use tokio::{
    sync::watch,
    task::{JoinHandle, spawn_blocking},
    time::sleep,
};
use wire::{
    CommandRefused, ForgetStored, Message, OpenRemoteSession, Policy, RemoteTicket,
    command_refused,
    remote::{RESTART_LIMIT, SessionOrder},
    server_message::Body,
};

use crate::{
    abilities,
    credentials::{self, Credentials},
    session::{self, TURNED_OFF},
    stage::Stage,
    transfers,
};

/// A device that is still there after so long does not restart.
const STOPPED_AFTER: Duration = Duration::from_secs(120);

/// The agent's sessions, on this device's console.
pub fn sessions(with: Sessions) -> Monitor {
    #[cfg(target_os = "macos")]
    if !release::MACOS_SESSIONS {
        return sessions_on(with, Arc::new(crate::stage::NoScreen));
    }
    sessions_on(with, Arc::new(crate::console::Console::default()))
}

struct Current {
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
}

pub fn sessions_on(mut with: Sessions, stage: Arc<dyn Stage>) -> Monitor {
    Box::pin(async move {
        // First of all: a device never stays in safe mode by accident.
        stage.begin(&with.state);
        // Files that are there in part are for a session that goes on after a
        // restart. If none does, they go.
        let state = with.state.clone();
        let sweep = move |except: Option<String>| {
            let state = state.clone();
            spawn_blocking(move || transfers::sweep(&state, except.as_deref()))
        };
        let mut revoked = with.revoked.clone();
        let mut archived = false;
        let mut swept = false;
        let goes_on = sleep(RESTART_LIMIT);
        tokio::pin!(goes_on);
        let seen = Seen::load(with.state.join("remote-sessions.json"));
        let mut current: Option<Current> = None;
        // The server cannot know it otherwise after the agent was installed
        // anew.
        with.outbox.push(credentials::kept(&with.state));
        let (again, asked) = watch::channel(());
        let _telling = Telling(tokio::spawn(tell_desktop(
            stage.clone(),
            with.outbox.clone(),
            asked,
        )));
        loop {
            let busy = current.is_some();
            with.busy
                .send_if_modified(|b| std::mem::replace(b, busy) != busy);
            let over = async {
                match &mut current {
                    Some(c) => {
                        let _ = (&mut c.task).await;
                    }
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                message = with.messages.recv() => match message {
                    // The server calls again when the device is back.
                    Some(Body::OpenRemoteSession(_)) if seen.is_restarting() => {
                        tracing::info!("no session begins now: the device restarts");
                    }
                    Some(Body::OpenRemoteSession(OpenRemoteSession { ticket: Some(ticket) })) => {
                        match check(&with, &seen, &ticket) {
                            Ok(order) => {
                                // The server has one at a time: the one
                                // before is over, whether we know it or not.
                                if let Some(before) = current.take() {
                                    before.stop.send_replace(true);
                                    let _ = before.task.await;
                                }
                                let _ = sweep(Some(ticket.session_id.clone())).await;
                                let (stop, stopped) = watch::channel(false);
                                let session = session::Session {
                                    identity: with.identity.clone(),
                                    version: with.version.clone(),
                                    policy: with.policy.clone(),
                                    revoked: with.revoked.clone(),
                                    stopped,
                                    stage: stage.clone(),
                                    state: with.state.clone(),
                                    seen: seen.clone(),
                                    ticket,
                                    order,
                                };
                                let task = tokio::spawn(session.run());
                                current = Some(Current { stop, task });
                            }
                            Err(reason) => {
                                tracing::error!(id = ticket.session_id, reason, "refused a session");
                                with.outbox.push(CommandRefused {
                                    purpose: command_refused::Purpose::RemoteSession.into(),
                                    id: ticket.session_id,
                                    reason,
                                });
                            }
                        }
                    }
                    Some(Body::ForgetStored(forget)) => {
                        if let Err(reason) = self::forget(&with, &seen, &stage, &forget) {
                            tracing::error!(reason, "stored credentials are not forgotten");
                        }
                        with.outbox.push(credentials::kept(&with.state));
                    }
                    Some(_) => {}
                    None => return,
                },
                () = over => {
                    current = None;
                    again.send_replace(());
                    with.outbox.push(credentials::kept(&with.state));
                    // One that is cut off by a restart goes on after it.
                    if !seen.is_restarting() {
                        swept = true;
                        sweep(None);
                    }
                }
                // The device was archived: what technicians left here goes.
                Ok(()) = async { revoked.wait_for(|r| *r != archived).await.map(drop) } => {
                    archived = !archived;
                    if archived {
                        let state = with.state.clone();
                        let _ = spawn_blocking(move || credentials::forget_all(&state)).await;
                        with.outbox.push(credentials::kept(&with.state));
                    }
                }
                () = &mut goes_on, if !swept => {
                    swept = true;
                    if current.is_none() {
                        sweep(None);
                    }
                }
            }
        }
    })
}

/// How often it is looked whether the screen can be shown.
const LOOK_EVERY: Duration = Duration::from_secs(5);

/// Ends with whoever has it.
struct Telling(JoinHandle<()>);

impl Drop for Telling {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Tells the server whether the screen can be shown and what can be done in a
/// session, whenever that has changed. What only the service knows is looked at
/// at the start and when `asked`: it takes longer.
async fn tell_desktop(stage: Arc<dyn Stage>, outbox: Outbox, mut asked: watch::Receiver<()>) {
    let mut said = None;
    loop {
        asked.mark_unchanged();
        let stage_now = stage.clone();
        let Ok(service) = spawn_blocking(move || abilities::service(&*stage_now)).await else {
            return;
        };
        loop {
            let stage_now = stage.clone();
            let Ok(mut now) = spawn_blocking(move || stage_now.desktop()).await else {
                return;
            };
            now.abilities.splice(0..0, service.iter().cloned());
            if said.as_ref() != Some(&now) {
                outbox.push(now.clone());
                said = Some(now);
            }
            tokio::select! {
                () = sleep(LOOK_EVERY) => {}
                done = asked.changed() => match done {
                    Ok(()) => break,
                    Err(_) => return,
                },
            }
        }
    }
}

/// Orders that were taken and have not expired. On the disk, so that a restart
/// does not make one good again.
#[derive(Clone)]
pub struct Seen(Arc<Mutex<Orders>>);

struct Orders {
    path: PathBuf,
    /// When they expire, by id.
    orders: HashMap<String, i64>,
    /// When the device was told to restart.
    restarted: Option<Instant>,
}

impl Seen {
    pub fn load(path: PathBuf) -> Self {
        let orders = match fs::read(&path) {
            Ok(text) => serde_json::from_slice(&text).unwrap_or_default(),
            Err(e) => {
                if e.kind() != ErrorKind::NotFound {
                    tracing::warn!(error = %e, "cannot read which sessions there were");
                }
                HashMap::new()
            }
        };
        Self(Arc::new(Mutex::new(Orders {
            path,
            orders,
            restarted: None,
        })))
    }

    fn orders(&self) -> MutexGuard<'_, Orders> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The device restarts now.
    pub fn restarts(&self) {
        self.orders().restarted = Some(Instant::now());
    }

    /// Whether it is about to go. Not for ever: somebody may have stopped it.
    pub fn is_restarting(&self) -> bool {
        let at = self.orders().restarted;
        at.is_some_and(|at| at.elapsed() < STOPPED_AFTER)
    }

    pub fn note(&self, id: &str, expires_at: i64, now: i64) -> Result<(), String> {
        self.orders().note(id, expires_at, now)
    }
}

impl Orders {
    fn note(&mut self, id: &str, expires_at: i64, now: i64) -> Result<(), String> {
        if self.orders.contains_key(id) {
            return Err("it was used before".into());
        }
        self.orders.retain(|_, expires| *expires >= now);
        self.orders.insert(id.to_owned(), expires_at);
        serde_json::to_vec(&self.orders)
            .map_err(|e| e.to_string())
            .and_then(|text| link::write_private(&self.path, &text).map_err(|e| e.to_string()))
            .map_err(|e| format!("the device cannot note that it was used: {e}"))
    }
}

/// Forgets what a technician stored here, if the server has signed that.
fn forget(
    with: &Sessions,
    seen: &Seen,
    stage: &Arc<dyn Stage>,
    order: &ForgetStored,
) -> Result<(), String> {
    let identity = Identity::load(&with.identity).map_err(|e| e.to_string())?;
    let key = identity
        .command_key
        .ok_or("this device does not know the server's command key")?;
    let now = link::clock_ms() / 1000;
    Command {
        purpose: Purpose::ForgetCredentials,
        device_id: &identity.device_id,
        id: &order.id,
        expires_at: order.expires_at,
        content: order.user_id.as_bytes(),
    }
    .verify(&key, &order.signature, now)
    .map_err(|e| e.to_string())?;
    seen.note(&order.id, order.expires_at, now)?;
    Credentials::new(stage.clone(), &with.state, &order.user_id).forget()
}

/// What is ordered, if the order is good and the policy allows it.
fn check(with: &Sessions, seen: &Seen, ticket: &RemoteTicket) -> Result<SessionOrder, String> {
    let id = &ticket.session_id;
    if !(1..=36).contains(&id.len()) || !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
        return Err("it has no proper id".into());
    }
    let identity = Identity::load(&with.identity).map_err(|e| e.to_string())?;
    let key = identity
        .command_key
        .ok_or("this device does not know the server's command key")?;
    let now = link::clock_ms() / 1000;
    Command {
        purpose: Purpose::RemoteSession,
        device_id: &identity.device_id,
        id,
        expires_at: ticket.expires_at,
        content: &ticket.order,
    }
    .verify(&key, &ticket.signature, now)
    .map_err(|e| e.to_string())?;
    if !allowed(with.policy.borrow().as_ref()) {
        return Err(TURNED_OFF.into());
    }
    let order = SessionOrder::decode(&*ticket.order).map_err(|e| e.to_string())?;
    // After a restart it is called again.
    let once = match order.restarts {
        0 => id.clone(),
        n => format!("{id} {n}"),
    };
    seen.note(&once, ticket.expires_at, now)?;
    Ok(order)
}

pub fn allowed(policy: Option<&Policy>) -> bool {
    policy.is_some_and(|p| p.remote_access)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use signing::Key;
    use tokio::sync::mpsc;
    use wire::remote::{AtDevice, at_device::Ask};

    use super::*;

    #[test]
    fn an_order_that_was_changed_after_signing_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let key = Key::generate().unwrap();
        let identity = dir.path().join("device.toml");
        let device = Identity {
            server_url: "https://outpost.example.com".into(),
            device_id: "0192f0c4".into(),
            key: Key::generate().unwrap(),
            command_key: Some(key.public()),
        };
        device.save(&identity).unwrap();
        let policy = Policy {
            remote_access: true,
            ..Policy::default()
        };
        let with = Sessions {
            outbox: Outbox::default(),
            state: dir.path().into(),
            identity,
            version: "0.1.0".into(),
            policy: watch::channel(Some(policy)).1,
            revoked: watch::channel(false).1,
            messages: mpsc::unbounded_channel().1,
            busy: watch::channel(false).0,
        };
        let seen = Seen::load(dir.path().join("orders.json"));
        let asks = |ask: Ask| SessionOrder {
            at_device: Some(AtDevice {
                ask: ask.into(),
                wait_seconds: 30,
                ..AtDevice::default()
            }),
            ..SessionOrder::default()
        };
        let good = asks(Ask::Always);
        let content = good.encode_to_vec();
        let expires_at = link::clock_ms() / 1000 + 60;
        let signature = Command {
            purpose: Purpose::RemoteSession,
            device_id: "0192f0c4",
            id: "a1",
            expires_at,
            content: &content,
        }
        .sign(&key);
        let mut ticket = RemoteTicket {
            session_id: "a1".into(),
            expires_at,
            signature: signature.to_vec(),
            ..RemoteTicket::default()
        };
        let unasked = SessionOrder {
            at_device: None,
            ..good.clone()
        };
        let mut allows = good.clone();
        allows.at_device.as_mut().unwrap().allow_unanswered = true;
        for changed in [asks(Ask::Never), unasked, allows] {
            ticket.order = changed.encode_to_vec();
            let refused = check(&with, &seen, &ticket).unwrap_err();
            assert_eq!(refused, "the signature is not valid");
        }
        // As it was signed it is good.
        ticket.order = content;
        assert_eq!(check(&with, &seen, &ticket).unwrap(), good);
    }
}
