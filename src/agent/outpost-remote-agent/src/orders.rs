// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Taking orders for sessions: only what the server signed, for this device,
//! and each once.

use std::{collections::HashMap, fs, io::ErrorKind, path::PathBuf, sync::Arc};

use agent::{Monitor, Sessions};
use link::Identity;
use signing::{Command, Purpose};
use tokio::{sync::watch, task::JoinHandle};
use wire::{
    CommandRefused, Message, OpenRemoteSession, Policy, RemoteTicket, command_refused,
    remote::SessionOrder, server_message::Body,
};

use crate::{
    session::{self, TURNED_OFF},
    stage::Stage,
};

/// The agent's sessions, on this device's console.
pub fn sessions(with: Sessions) -> Monitor {
    #[cfg(windows)]
    return sessions_on(with, Arc::new(crate::console::Console));
    #[cfg(not(windows))]
    {
        use crate::stage::NoScreen;
        sessions_on(with, Arc::new(NoScreen))
    }
}

struct Current {
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
}

pub fn sessions_on(mut with: Sessions, stage: Arc<dyn Stage>) -> Monitor {
    Box::pin(async move {
        let mut seen = Seen::load(with.state.join("remote-sessions.json"));
        let mut current: Option<Current> = None;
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
                    Some(Body::OpenRemoteSession(OpenRemoteSession { ticket: Some(ticket) })) => {
                        match check(&with, &mut seen, &ticket) {
                            Ok(order) => {
                                // The server has one at a time: the one
                                // before is over, whether we know it or not.
                                if let Some(before) = current.take() {
                                    before.stop.send_replace(true);
                                    let _ = before.task.await;
                                }
                                let (stop, stopped) = watch::channel(false);
                                let session = session::Session {
                                    identity: with.identity.clone(),
                                    version: with.version.clone(),
                                    policy: with.policy.clone(),
                                    revoked: with.revoked.clone(),
                                    stopped,
                                    stage: stage.clone(),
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
                    Some(_) => {}
                    None => return,
                },
                () = over => current = None,
            }
        }
    })
}

/// Orders that were taken and have not expired. On the disk, so that a restart
/// does not make one good again.
struct Seen {
    path: PathBuf,
    /// When they expire, by id.
    orders: HashMap<String, i64>,
}

impl Seen {
    fn load(path: PathBuf) -> Self {
        let orders = match fs::read(&path) {
            Ok(text) => serde_json::from_slice(&text).unwrap_or_default(),
            Err(e) => {
                if e.kind() != ErrorKind::NotFound {
                    tracing::warn!(error = %e, "cannot read which sessions there were");
                }
                HashMap::new()
            }
        };
        Self { path, orders }
    }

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

/// What is ordered, if the order is good and the policy allows it.
fn check(with: &Sessions, seen: &mut Seen, ticket: &RemoteTicket) -> Result<SessionOrder, String> {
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
    seen.note(id, ticket.expires_at, now)?;
    Ok(order)
}

pub fn allowed(policy: Option<&Policy>) -> bool {
    policy.is_some_and(|p| p.remote_access)
}
