// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Removing Outpost from the device when the server orders it.
//!
//! The agent says that it is ready and then waits until the server refuses it:
//! only then has the server let go of the device, and nothing is lost if the
//! connection breaks in between, for the order comes again. The installed
//! uninstaller does the rest, on its own.

use std::{fs, future::pending, io::ErrorKind, path::PathBuf, sync::Arc, time::Duration};

use link::Identity;
use service::{Places, detached, executable};
use signing::{Command, Purpose};
use tokio::{
    task::spawn_blocking,
    time::{Instant, sleep_until},
};
use wire::{
    CommandRefused, Uninstall, UninstallState, command_refused, server_message::Body,
    uninstall_state::Kind,
};

use crate::{Commands, Monitor};

/// Refused after this long, it is because of something else.
const WAIT: Duration = Duration::from_secs(10 * 60);

/// The uninstaller, or what stands in for it in tests.
#[derive(Clone)]
struct Uninstaller {
    /// Whether it is there and runs; the error says why not.
    check: Arc<dyn Fn() -> Result<(), String> + Send + Sync>,
    start: Arc<dyn Fn() -> Result<(), String> + Send + Sync>,
}

impl Uninstaller {
    fn installed() -> Self {
        let program = Places::standard()
            .programs
            .join(executable("outpost-setup"));
        let checked = program.clone();
        Self {
            check: Arc::new(move || {
                let out = std::process::Command::new(&checked)
                    .arg("--version")
                    .stdin(std::process::Stdio::null())
                    .output()
                    .map_err(|e| format!("cannot run {}: {e}", checked.display()))?;
                out.status
                    .success()
                    .then_some(())
                    .ok_or_else(|| format!("{} does not run: {}", checked.display(), out.status))
            }),
            start: Arc::new(move || {
                detached::start(&program, &["uninstall", "--silent"]).map_err(|e| e.to_string())
            }),
        }
    }
}

pub fn uninstall(with: Commands) -> Monitor {
    Box::pin(carry_out(with, Uninstaller::installed()))
}

async fn carry_out(mut with: Commands, uninstaller: Uninstaller) {
    let mut done = Done::load(with.state.join("uninstall.json"));
    // The order the server was told of, and until when that counts.
    let mut ready: Option<(String, Instant)> = None;
    loop {
        // No update in between.
        with.busy.send_if_modified(|b| {
            let now = ready.is_some();
            std::mem::replace(b, now) != now
        });
        let waiting = ready.is_some();
        let until = ready.as_ref().map(|(_, until)| *until);
        tokio::select! {
            message = with.messages.recv() => match message {
                Some(Body::Uninstall(order)) => {
                    if let Err(reason) = check(&with, &done, &order) {
                        tracing::error!(id = order.order_id, reason, "refused to uninstall");
                        with.outbox.push(CommandRefused {
                            purpose: command_refused::Purpose::Uninstall.into(),
                            id: order.order_id,
                            reason,
                        });
                        continue;
                    }
                    let look = uninstaller.check.clone();
                    let found = spawn_blocking(move || look())
                        .await
                        .unwrap_or_else(|e| Err(e.to_string()));
                    let (kind, reason) = match found {
                        Ok(()) => {
                            tracing::info!(id = order.order_id, "ready to uninstall");
                            ready = Some((order.order_id.clone(), Instant::now() + WAIT));
                            (Kind::Starting, String::new())
                        }
                        Err(reason) => {
                            tracing::error!(id = order.order_id, reason, "cannot uninstall");
                            (Kind::Failed, reason)
                        }
                    };
                    with.outbox.push(UninstallState {
                        order_id: order.order_id,
                        kind: kind.into(),
                        reason,
                    });
                }
                Some(Body::CancelUninstall(c)) => {
                    ready.take_if(|(id, _)| *id == c.order_id);
                }
                Some(_) => {}
                None => return,
            },
            true = async { with.revoked.wait_for(|r| *r).await.is_ok() }, if waiting => {
                let Some((id, _)) = ready.take() else { continue };
                if let Err(e) = done.note(&id) {
                    tracing::warn!(error = e, "cannot note that this was carried out");
                }
                let start = uninstaller.start.clone();
                match spawn_blocking(move || start()).await {
                    Ok(Ok(())) => tracing::info!(id, "the uninstaller has started"),
                    Ok(Err(error)) => tracing::error!(id, error, "cannot start the uninstaller"),
                    Err(error) => tracing::error!(id, %error, "cannot start the uninstaller"),
                }
            }
            () = async {
                match until {
                    Some(until) => sleep_until(until).await,
                    None => pending().await,
                }
            } => ready = None,
        }
    }
}

/// The orders that were carried out: none is a second time.
struct Done {
    path: PathBuf,
    orders: String,
}

impl Done {
    fn load(path: PathBuf) -> Self {
        let orders = fs::read_to_string(&path).unwrap_or_else(|e| {
            if e.kind() != ErrorKind::NotFound {
                tracing::warn!(error = %e, "cannot read which orders were carried out");
            }
            String::new()
        });
        Self { path, orders }
    }

    fn has(&self, id: &str) -> bool {
        self.orders.lines().any(|l| l == id)
    }

    fn note(&mut self, id: &str) -> Result<(), String> {
        self.orders.push_str(id);
        self.orders.push('\n');
        link::write_private(&self.path, self.orders.as_bytes()).map_err(|e| e.to_string())
    }
}

/// Whether the server's key signed this, for this device, and lately.
fn check(with: &Commands, done: &Done, order: &Uninstall) -> Result<(), String> {
    let id = &order.order_id;
    if !(1..=36).contains(&id.len()) || !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
        return Err("it has no proper id".into());
    }
    let identity = Identity::load(&with.identity).map_err(|e| e.to_string())?;
    let key = identity
        .command_key
        .ok_or("this device does not know the server's command key")?;
    Command {
        purpose: Purpose::Uninstall,
        device_id: &identity.device_id,
        id,
        expires_at: order.expires_at,
        content: &[],
    }
    .verify(&key, &order.signature, link::clock_ms() / 1000)
    .map_err(|e| e.to_string())?;
    if done.has(id) {
        return Err("it was carried out before".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::atomic::{AtomicUsize, Ordering};

    use link::{Outbox, Queues};
    use signing::Key;
    use tokio::{
        sync::{mpsc, watch},
        time::sleep,
    };
    use wire::agent_message;

    use super::*;

    const DEVICE: &str = "0192f0c4-0000-7000-8000-0000000000d1";
    const ORDER: &str = "0192f0c4-0000-7000-8000-0000000000e1";

    struct Bed {
        dir: tempfile::TempDir,
        key: Key,
        outbox: Outbox,
        revoked: watch::Sender<bool>,
        busy: watch::Sender<bool>,
        messages: mpsc::UnboundedSender<Body>,
        started: Arc<AtomicUsize>,
    }

    impl Bed {
        fn new(broken: Option<&'static str>) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let key = Key::generate().unwrap();
            Identity {
                device_id: DEVICE.into(),
                server_url: "https://outpost.example.com".into(),
                key: Key::generate().unwrap(),
                command_key: Some(key.public()),
            }
            .save(&dir.path().join("device.toml"))
            .unwrap();
            let mut bed = Self {
                dir,
                key,
                outbox: Outbox::default(),
                revoked: watch::Sender::new(false),
                busy: watch::Sender::new(false),
                messages: mpsc::unbounded_channel().0,
                started: Arc::default(),
            };
            bed.start(broken);
            bed
        }

        /// Starts the agent's part, as after a restart.
        fn start(&mut self, broken: Option<&'static str>) {
            let (messages, heard) = mpsc::unbounded_channel();
            self.messages = messages;
            let state = self.dir.path();
            let with = Commands {
                outbox: self.outbox.clone(),
                queues: Queues::open(state),
                state: state.to_owned(),
                identity: state.join("device.toml"),
                version: "1.0.0".into(),
                policy: watch::Sender::new(None).subscribe(),
                revoked: self.revoked.subscribe(),
                connected: watch::Sender::new(true).subscribe(),
                messages: heard,
                patched: watch::Sender::new(None),
                busy: self.busy.clone(),
            };
            let started = self.started.clone();
            let uninstaller = Uninstaller {
                check: Arc::new(move || broken.map_or(Ok(()), |b| Err(b.into()))),
                start: Arc::new(move || {
                    started.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                }),
            };
            tokio::spawn(carry_out(with, uninstaller));
        }

        fn order(&self, device: &str, key: &Key, purpose: Purpose) {
            let expires_at = link::clock_ms() / 1000 + 60;
            let signature = Command {
                purpose,
                device_id: device,
                id: ORDER,
                expires_at,
                content: &[],
            }
            .sign(key);
            let order = Uninstall {
                order_id: ORDER.into(),
                expires_at,
                signature: signature.to_vec(),
            };
            self.messages.send(Body::Uninstall(order)).unwrap();
        }

        /// What the agent says next.
        async fn said(&self, count: usize) -> agent_message::Body {
            for _ in 0..500 {
                if let Some(m) = self.outbox.messages().get(count - 1) {
                    return m.body.clone().unwrap();
                }
                sleep(Duration::from_millis(10)).await;
            }
            panic!("it said nothing");
        }

        /// It has been started, once: that may take a moment.
        async fn is_started(&self) {
            for _ in 0..500 {
                if self.started.load(Ordering::SeqCst) > 0 {
                    break;
                }
                sleep(Duration::from_millis(10)).await;
            }
            assert_eq!(self.starts().await, 1);
        }

        async fn starts(&self) -> usize {
            sleep(Duration::from_millis(100)).await;
            self.started.load(Ordering::SeqCst)
        }
    }

    fn state(body: &agent_message::Body) -> (Kind, &str) {
        match body {
            agent_message::Body::UninstallState(s) => (s.kind(), &s.reason),
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn it_starts_once_the_server_has_let_go() {
        let mut bed = Bed::new(None);
        bed.order(DEVICE, &bed.key, Purpose::Uninstall);
        assert_eq!(state(&bed.said(1).await), (Kind::Starting, ""));
        assert_eq!(bed.starts().await, 0);
        assert!(*bed.busy.borrow());
        // Again, as after a broken connection.
        bed.order(DEVICE, &bed.key, Purpose::Uninstall);
        assert_eq!(state(&bed.said(2).await), (Kind::Starting, ""));
        bed.revoked.send_replace(true);
        bed.is_started().await;

        // Never a second time, also not by an agent that has started again.
        bed.revoked.send_replace(false);
        bed.start(None);
        bed.order(DEVICE, &bed.key, Purpose::Uninstall);
        let agent_message::Body::CommandRefused(r) = bed.said(3).await else {
            panic!("not refused");
        };
        assert_eq!(r.purpose(), command_refused::Purpose::Uninstall);
        assert!(r.reason.contains("before"), "{}", r.reason);
    }

    #[tokio::test]
    async fn orders_of_others_and_for_others_are_refused() {
        let bed = Bed::new(None);
        bed.order(DEVICE, &Key::generate().unwrap(), Purpose::Uninstall);
        bed.order(
            "0192f0c4-0000-7000-8000-0000000000d2",
            &bed.key,
            Purpose::Uninstall,
        );
        // Signed for something else.
        bed.order(DEVICE, &bed.key, Purpose::Restart);
        let unsigned = Uninstall {
            order_id: ORDER.into(),
            expires_at: i64::MAX,
            signature: Vec::new(),
        };
        bed.messages.send(Body::Uninstall(unsigned)).unwrap();
        for n in 1..=4 {
            let said = bed.said(n).await;
            assert!(
                matches!(said, agent_message::Body::CommandRefused(_)),
                "{said:?}"
            );
        }
        bed.revoked.send_replace(true);
        assert_eq!(bed.starts().await, 0);
    }

    #[tokio::test]
    async fn a_cancelled_one_and_one_that_cannot_change_nothing() {
        let bed = Bed::new(None);
        bed.order(DEVICE, &bed.key, Purpose::Uninstall);
        bed.said(1).await;
        let cancel = wire::CancelUninstall {
            order_id: ORDER.into(),
        };
        bed.messages.send(Body::CancelUninstall(cancel)).unwrap();
        assert_eq!(bed.starts().await, 0);
        // Archived for another reason.
        bed.revoked.send_replace(true);
        assert_eq!(bed.starts().await, 0);

        let bed = Bed::new(Some("it is gone"));
        bed.order(DEVICE, &bed.key, Purpose::Uninstall);
        assert_eq!(state(&bed.said(1).await), (Kind::Failed, "it is gone"));
        bed.revoked.send_replace(true);
        assert_eq!(bed.starts().await, 0);
    }
}
