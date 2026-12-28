// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Terminals on a device: each a shell of the system account, on a
//! connection of its own, and only with a ticket the server has signed.

use std::{
    collections::HashMap,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    time::Duration,
};

use agent::{Commands, Monitor};
use link::{
    Identity,
    terminal::{Receiver, Sender},
};
use pty::{Shell, Size, Terminal};
use signing::{Command, Purpose};
use tokio::{
    sync::{mpsc, watch},
    task::JoinSet,
    time::{Instant, sleep_until, timeout},
};
use wire::{
    CommandRefused, HEARTBEAT_EVERY, Heartbeat, Message, Policy, SILENCE_LIMIT, TerminalData,
    TerminalEnd, TerminalRequest, TerminalTicket, command_refused, server_message::Body,
    terminal_request,
};

/// Terminals at once.
const MOST: usize = 4;
const GOODBYE: Duration = Duration::from_secs(2);

pub fn terminals(mut with: Commands) -> Monitor {
    Box::pin(async move {
        pty::end_leftovers();
        let mut seen = Seen::load(with.state.join("terminals.json"));
        let mut open = JoinSet::new();
        loop {
            let busy = !open.is_empty();
            with.busy
                .send_if_modified(|b| std::mem::replace(b, busy) != busy);
            tokio::select! {
                message = with.messages.recv() => match message {
                    Some(Body::OpenTerminal(wire::OpenTerminal { ticket: Some(ticket) })) => {
                        match check(&with, &mut seen, open.len(), &ticket) {
                            Ok(request) => {
                                open.spawn(session(Session {
                                    identity: with.identity.clone(),
                                    version: with.version.clone(),
                                    policy: with.policy.clone(),
                                    ticket,
                                    request,
                                }));
                            }
                            Err(reason) => {
                                tracing::error!(id = ticket.session_id, reason, "refused a terminal");
                                with.outbox.push(CommandRefused {
                                    purpose: command_refused::Purpose::Terminal.into(),
                                    id: ticket.session_id,
                                    reason,
                                });
                            }
                        }
                    }
                    Some(_) => {}
                    None => return,
                },
                Some(_) = open.join_next() => {}
            }
        }
    })
}

/// Tickets that were used and have not expired. On the disk, so that a
/// restart does not make one good again.
struct Seen {
    path: PathBuf,
    /// When they expire, by id.
    tickets: HashMap<String, i64>,
}

impl Seen {
    fn load(path: PathBuf) -> Self {
        let tickets = match fs::read(&path) {
            Ok(text) => serde_json::from_slice(&text).unwrap_or_default(),
            Err(e) => {
                if e.kind() != ErrorKind::NotFound {
                    tracing::warn!(error = %e, "cannot read which terminals were opened");
                }
                HashMap::new()
            }
        };
        Self { path, tickets }
    }

    /// Notes one that is new; an error for one that is not, and when it
    /// cannot be noted.
    fn note(&mut self, id: &str, expires_at: i64, now: i64) -> Result<(), String> {
        if self.tickets.contains_key(id) {
            return Err("it was used before".into());
        }
        self.tickets.retain(|_, expires| *expires >= now);
        self.tickets.insert(id.to_owned(), expires_at);
        serde_json::to_vec(&self.tickets)
            .map_err(|e| e.to_string())
            .and_then(|text| link::write_private(&self.path, &text).map_err(|e| e.to_string()))
            .map_err(|e| format!("the device cannot note that it was used: {e}"))
    }
}

/// What the ticket is for, if it is good and the policy allows it.
fn check(
    with: &Commands,
    seen: &mut Seen,
    open: usize,
    ticket: &TerminalTicket,
) -> Result<TerminalRequest, String> {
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
        purpose: Purpose::Terminal,
        device_id: &identity.device_id,
        id,
        expires_at: ticket.expires_at,
        content: &ticket.request,
    }
    .verify(&key, &ticket.signature, now)
    .map_err(|e| e.to_string())?;
    if !allowed(with.policy.borrow().as_ref()) {
        return Err(TURNED_OFF.into());
    }
    if open >= MOST {
        return Err(format!("{MOST} terminals are open on this device"));
    }
    let request = TerminalRequest::decode(&*ticket.request).map_err(|e| e.to_string())?;
    seen.note(id, ticket.expires_at, now)?;
    Ok(request)
}

const TURNED_OFF: &str = "this device's policy has Terminal off";

fn allowed(policy: Option<&Policy>) -> bool {
    policy.is_some_and(|p| p.terminal)
}

async fn turned_off(policy: &mut watch::Receiver<Option<Policy>>) {
    let _ = policy.wait_for(|p| !allowed(p.as_ref())).await;
}

struct Session {
    identity: PathBuf,
    version: String,
    policy: watch::Receiver<Option<Policy>>,
    ticket: TerminalTicket,
    request: TerminalRequest,
}

async fn session(s: Session) {
    let id = s.ticket.session_id.clone();
    let (mut to, from) = match connect(&s.identity, &s.version, s.ticket).await {
        Ok(connection) => connection,
        Err(error) => {
            tracing::warn!(id, %error, "cannot connect for a terminal");
            return;
        }
    };
    let shell = match s.request.shell() {
        terminal_request::Shell::CommandPrompt => Shell::CommandPrompt,
        terminal_request::Shell::Login => Shell::Login,
        _ => Shell::PowerShell,
    };
    let size = Size::new(s.request.columns, s.request.rows);
    let terminal = match Terminal::open(shell, size, &id) {
        Ok(terminal) => terminal,
        Err(error) => {
            tracing::error!(id, %error, "cannot open a terminal");
            let reason = format!("the device could not open it: {error}");
            let _ = to.send(TerminalEnd { reason }).await;
            to.close().await;
            return;
        }
    };
    tracing::info!(id, "a terminal opened");
    run(terminal, to, from, s.policy).await;
    tracing::info!(id, "a terminal ended");
}

async fn connect(
    identity: &Path,
    version: &str,
    ticket: TerminalTicket,
) -> Result<(Sender, Receiver), link::Error> {
    let (mut to, from) = link::terminal::connect(identity, version).await?;
    to.send(ticket).await?;
    Ok((to, from))
}

/// Carries what is typed and shown until either side is done.
async fn run(
    mut terminal: Terminal,
    mut to: Sender,
    mut from: Receiver,
    mut policy: watch::Receiver<Option<Policy>>,
) {
    let (_, nothing) = mpsc::channel(1);
    let mut output = std::mem::replace(&mut terminal.output, nothing);
    let input = terminal.input.clone();
    let (sizes, mut resized) = mpsc::unbounded_channel();

    // While the server does not take what is shown, this waits, then the
    // terminal, and then whatever prints. What is typed still gets through.
    let show = async {
        let mut said = Instant::now();
        loop {
            let sent = tokio::select! {
                piece = output.recv() => match piece {
                    Some(data) => to.send(TerminalData { data }).await,
                    // The shell has ended.
                    None => return Some(String::new()),
                },
                () = turned_off(&mut policy) => {
                    return Some(TURNED_OFF.to_owned());
                }
                () = sleep_until(said + HEARTBEAT_EVERY) => to.send(Heartbeat {}).await,
            };
            if sent.is_err() {
                return None;
            }
            said = Instant::now();
        }
    };
    let hear = async {
        while let Ok(Ok(body)) = timeout(SILENCE_LIMIT, from.next()).await {
            match body {
                Body::TerminalData(d) => {
                    // Gone when the shell is, whose last words still matter.
                    let _ = input.send(d.data).await;
                }
                Body::TerminalSize(s) => {
                    let _ = sizes.send(Size::new(s.columns, s.rows));
                }
                Body::TerminalEnd(_) => return,
                _ => {}
            }
        }
    };
    let keep = async {
        loop {
            tokio::select! {
                // Closes the output, which ends all of this.
                () = terminal.ended() => std::future::pending().await,
                Some(size) = resized.recv() => {
                    if let Err(e) = terminal.resize(size) {
                        tracing::warn!(error = %e, "cannot resize a terminal");
                    }
                }
            }
        }
    };
    let reason = tokio::select! {
        reason = show => reason,
        () = hear => None,
        () = keep => None,
    };
    // Before anything else: this may wait for the network.
    terminal.end().await;
    if let Some(reason) = reason {
        let _ = to.send(TerminalEnd { reason }).await;
    }
    to.close().await;
    // Closing with something unread would take back what was said last.
    let _ = timeout(GOODBYE, async { while from.next().await.is_ok() {} }).await;
}
