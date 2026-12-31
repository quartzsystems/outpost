// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What the Communicator policy has the device show: the server says it, it is
//! kept for as long as the server cannot be reached, and `outpost-tray` shows
//! it. What the policy says of remote sessions is not known here: that is the
//! other agent's.

use std::{fs, path::PathBuf, sync::Arc};

use agent::{Commands, Monitor};
use link::Outbox;
use tokio::sync::watch;
use trays::Desktops;
use wire::{Communicator, CommunicatorState, Message as _, TrayState, server_message::Body};

/// As `ci/agents.sh` builds it; there is none after `cargo build`.
const TRAY: Option<&[u8]> = include!(concat!(env!("OUT_DIR"), "/tray.rs"));

pub fn communicator(with: Commands) -> Monitor {
    Box::pin(async move {
        // macOS has one, too, but only together with remote desktop.
        if cfg!(target_os = "macos") && !release::MACOS_SESSIONS {
            return;
        }
        let program = tokio::task::spawn_blocking(|| trays::program(TRAY)).await;
        let program = program.unwrap_or_else(|e| Err(std::io::Error::other(e)));
        match program {
            Ok(program) => follow(with, trays::system(program)).await,
            Err(error) => {
                tracing::error!(%error, "this device shows no icon in the tray");
                refuse(with, &error.to_string()).await;
            }
        }
    })
}

/// Says each time why there is no icon.
async fn refuse(mut with: Commands, why: &str) {
    while let Some(message) = with.messages.recv().await {
        if let Body::Communicator(shows) = message {
            say(&with.outbox, if shows.tray { why } else { "" });
        }
    }
}

fn say(outbox: &Outbox, problem: &str) {
    outbox.push(CommunicatorState {
        tray_problem: problem.into(),
    });
}

fn load(file: &PathBuf) -> Communicator {
    let kept = fs::read(file).ok();
    kept.and_then(|bytes| Communicator::decode(&*bytes).ok())
        .unwrap_or_default()
}

async fn follow(mut with: Commands, desktops: Arc<dyn Desktops>) {
    let file = with.state.join("communicator");
    let state = watch::Sender::new(TrayState {
        shows: Some(load(&file)),
        agent_version: with.version.clone(),
        connected: *with.connected.borrow_and_update(),
    });
    let problem = watch::Sender::new(String::new());
    let mut problems = problem.subscribe();
    let all = trays::keep(desktops, state.subscribe(), problem);
    let mut all = std::pin::pin!(all);
    loop {
        tokio::select! {
            () = &mut all => return,
            message = with.messages.recv() => match message {
                Some(Body::Communicator(shows)) => {
                    let is_new = state.send_if_modified(|s| {
                        let is_new = s.shows.as_ref() != Some(&shows);
                        s.shows = Some(shows.clone());
                        is_new
                    });
                    if is_new {
                        tracing::info!(version = shows.version, "another Communicator policy applies");
                        // Unwritten it still applies, until the next start.
                        if let Err(error) = link::write_private(&file, &shows.encode_to_vec()) {
                            tracing::warn!(%error, "cannot store what the tray shows");
                        }
                    }
                    say(&with.outbox, &problems.borrow());
                }
                Some(_) => {}
                None => return,
            },
            Ok(()) = with.connected.changed() => {
                let connected = *with.connected.borrow_and_update();
                state.send_modify(|s| s.connected = connected);
            }
            Ok(()) = problems.changed() => say(&with.outbox, &problems.borrow_and_update()),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::{io, sync::Mutex, time::Duration};

    use link::Queues;
    use tokio::sync::mpsc;
    use trays::Tray;
    use wire::{TrayNews, agent_message, pipe};

    use super::*;

    /// One desktop, whose tray says that it cannot and writes down the rest.
    #[derive(Clone, Default)]
    struct Pretend(Arc<Mutex<Vec<TrayState>>>);

    impl Desktops for Pretend {
        fn signed_in(&self) -> Vec<u32> {
            vec![1]
        }

        fn start(&self, _: u32) -> io::Result<Tray> {
            let (mut theirs, to) = io::pipe()?;
            let (from, mut output) = io::pipe()?;
            let told = self.0.clone();
            std::thread::spawn(move || {
                let news = TrayNews {
                    is_shown: false,
                    problem: "No tray here.".into(),
                };
                pipe::write(&mut output, &news).unwrap();
                while let Ok(state) = pipe::read(&mut theirs) {
                    told.lock().unwrap().push(state);
                }
            });
            Ok(Tray {
                to: Box::new(to),
                from: Box::new(from),
                guard: Box::new(()),
            })
        }
    }

    async fn until(what: impl Fn() -> bool) {
        for _ in 0..1000 {
            if what() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("it did not happen");
    }

    #[tokio::test]
    async fn what_the_server_says_is_shown_and_kept_for_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let connected = watch::Sender::new(true);
        let outbox = Outbox::default();
        let start = |desktops: Pretend| {
            let (say, messages) = mpsc::unbounded_channel();
            let with = Commands {
                outbox: outbox.clone(),
                queues: Queues::open(dir.path()),
                state: dir.path().to_owned(),
                identity: dir.path().join("device.toml"),
                version: "1.2.3".into(),
                policy: watch::Sender::new(None).subscribe(),
                revoked: watch::Sender::new(false).subscribe(),
                connected: connected.subscribe(),
                messages,
                patched: watch::Sender::new(None),
                busy: watch::Sender::new(false),
            };
            (say, tokio::spawn(follow(with, Arc::new(desktops))))
        };
        let first = Pretend::default();
        let (say, task) = start(first.clone());
        let shows = Communicator {
            version: 7,
            tray: true,
            name: "Acme Help".into(),
            ..Communicator::default()
        };
        say.send(Body::Communicator(shows.clone())).unwrap();
        until(|| !first.0.lock().unwrap().is_empty()).await;
        let told = first.0.lock().unwrap()[0].clone();
        assert_eq!(told.shows, Some(shows.clone()));
        assert_eq!((&*told.agent_version, told.connected), ("1.2.3", true));
        connected.send_replace(false);
        until(|| first.0.lock().unwrap().iter().any(|s| !s.connected)).await;
        until(|| {
            let last = outbox.messages().last().and_then(|m| m.body.clone());
            matches!(last, Some(agent_message::Body::CommunicatorState(s))
                if s.tray_problem == "No tray here.")
        })
        .await;
        task.abort();

        let again = Pretend::default();
        let (_say, task) = start(again.clone());
        until(|| !again.0.lock().unwrap().is_empty()).await;
        assert_eq!(again.0.lock().unwrap()[0].shows, Some(shows));
        task.abort();
    }
}
