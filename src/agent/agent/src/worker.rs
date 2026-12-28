// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The part of an agent that does its work: it holds the connection, reports
//! and looks after updates.

use std::{
    io::{self, Write},
    path::Path,
    time::Duration,
};

use link::{Event, Identity, Link, Outbox, share_of};
use service::Places;
use signing::manifest::{System, Version};
use tokio::{
    sync::{mpsc, oneshot, watch},
    time::{MissedTickBehavior, interval, sleep},
};
use update::{Kind, Memory, Updater, staged};
use wire::{Facts, UpdateProblem, Welcome, update_problem};

use crate::{
    Agent,
    supervisor::{CONNECTED, UPDATE},
};

/// How often the device is looked at for something to report.
const LOOK_EVERY: Duration = Duration::from_secs(60);
/// After a download that failed for no fault of the update.
const DOWNLOAD_AGAIN: Duration = Duration::from_secs(10 * 60);

pub fn memory(places: &Places, program: &str) -> Memory {
    Memory(places.state.join(format!("{program}.json")))
}

/// Runs until standard input ends.
pub fn run(agent: Agent, places: &Places) -> io::Result<()> {
    let version: Version = release::VERSION
        .parse()
        .map_err(|e| io::Error::other(format!("this build's version: {e}")))?;
    let system = System::current().ok_or_else(|| io::Error::other("no agent for this system"))?;
    let worker = Worker {
        updater: Updater {
            program: agent.service.program,
            system,
            version,
            key: update::built_in_key(),
        },
        memory: memory(places, agent.service.program),
        outbox: Outbox::default(),
        reported: None,
        updating: false,
        agent,
        places,
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(worker.work());
    // A lookup or a file operation that hangs must not keep it alive.
    runtime.shutdown_background();
    Ok(())
}

struct Worker<'a> {
    agent: Agent,
    places: &'a Places,
    updater: Updater,
    memory: Memory,
    outbox: Outbox,
    /// The facts the server has, or will have once it is reached.
    reported: Option<Facts>,
    updating: bool,
}

/// Tells the supervisor something.
fn say(line: &str) {
    let mut out = io::stdout();
    let _ = writeln!(out, "{line}").and_then(|()| out.flush());
}

/// Resolves when standard input ends: with the supervisor, or because it
/// wants this process to.
fn end_of_input() -> oneshot::Receiver<()> {
    let (ended, end) = oneshot::channel();
    // A thread of its own, since a read cannot be called off.
    std::thread::spawn(move || {
        let _ = io::copy(&mut io::stdin(), &mut io::sink());
        let _ = ended.send(());
    });
    end
}

impl Worker<'_> {
    async fn work(mut self) {
        let (events, mut news) = mpsc::unbounded_channel();
        let link = Link {
            role: self.agent.role,
            version: self.updater.version.to_string(),
            identity_file: self.places.identity(),
            outbox: self.outbox.clone(),
            events,
        };
        let (stop, stopped) = watch::channel(false);
        let connection = tokio::spawn(link.run(stopped));
        let (update, mut updated) = mpsc::unbounded_channel();
        let mut look = interval(LOOK_EVERY);
        look.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let end = end_of_input();
        tokio::pin!(end);
        loop {
            tokio::select! {
                _ = &mut end => break,
                event = news.recv() => match event {
                    Some(Event::Connected(welcome)) => self.connected(&welcome, &update).await,
                    Some(Event::Disconnected) => {}
                    None => break,
                },
                _ = look.tick() => self.report(false).await,
                version = updated.recv() => {
                    self.updating = false;
                    // The supervisor ends this process now.
                    if let Some(Some(version)) = version {
                        say(&format!("{UPDATE}{version}"));
                    }
                }
            }
        }
        stop.send_replace(true);
        let _ = connection.await;
    }

    /// Sends the facts if they changed, or in any case.
    async fn report(&mut self, anyway: bool) {
        let Some(look_up) = self.agent.facts else {
            return;
        };
        let Ok(mut facts) = tokio::task::spawn_blocking(look_up).await else {
            return;
        };
        if let Some(before) = &self.reported {
            // Computed from the time since, so it wavers with the clock.
            if facts.last_restart.abs_diff(before.last_restart) < 120 {
                facts.last_restart = before.last_restart;
            }
            // Unknown now, but it was the last one to be known.
            if facts.last_user.is_empty() {
                facts.last_user.clone_from(&before.last_user);
            }
        }
        if anyway || self.reported.as_ref() != Some(&facts) {
            self.outbox.push(facts.clone());
            self.reported = Some(facts);
        }
    }

    async fn connected(
        &mut self,
        welcome: &Welcome,
        update: &mpsc::UnboundedSender<Option<Version>>,
    ) {
        if let Err(e) = self.memory.connected(self.updater.version) {
            tracing::warn!(error = %e, "cannot note the connection");
        }
        say(CONNECTED);
        self.report(true).await;
        report_problem(&self.memory, &self.outbox);
        self.consider(welcome, update);
    }

    /// Starts an update if the server offers another version than this one.
    fn consider(&mut self, welcome: &Welcome, update: &mpsc::UnboundedSender<Option<Version>>) {
        let Ok(offered) = welcome.agent_version.parse::<Version>() else {
            return;
        };
        let name = offered.to_string();
        if self.updating || offered == self.updater.version || self.memory.failed_recently(&name) {
            return;
        }
        if offered < self.updater.version {
            let reason = format!("it is older than {}", self.updater.version);
            refuse(&self.memory, &self.outbox, &name, &reason);
            return;
        }
        self.updating = true;
        let wait = share_of(Duration::from_secs(welcome.update_spread_seconds.into()));
        tracing::info!(
            version = name,
            in_seconds = wait.as_secs(),
            "an update is available"
        );
        let (updater, memory, outbox, update) = (
            self.updater.clone(),
            self.memory.clone(),
            self.outbox.clone(),
            update.clone(),
        );
        let identity = self.places.identity();
        let to = staged(&self.places.program(&self.agent.service));
        tokio::spawn(async move {
            sleep(wait).await;
            let fetched = download(&updater, &identity, &to).await;
            let _ = update.send(match fetched {
                Ok(version) => Some(version),
                Err(reason) => {
                    refuse(&memory, &outbox, &name, &reason);
                    None
                }
            });
        });
    }
}

/// Downloads the update, however long it takes. An error is why it was
/// refused.
async fn download(updater: &Updater, identity: &Path, to: &Path) -> Result<Version, String> {
    loop {
        // The server may have moved since.
        let result = match Identity::load(identity) {
            Ok(identity) => updater.fetch(&identity.server_url, to).await,
            Err(e) => Err(e.into()),
        };
        match result {
            Ok(version) => return Ok(version),
            Err(update::Error::Refused(reason)) => return Err(reason),
            Err(update::Error::Later(reason)) => {
                tracing::warn!(reason, "the update cannot be downloaded yet");
                sleep(DOWNLOAD_AGAIN).await;
            }
        }
    }
}

fn refuse(memory: &Memory, outbox: &Outbox, version: &str, reason: &str) {
    tracing::error!(version, reason, "refused an update");
    if let Err(e) = memory.problem(Kind::Refused, version, reason) {
        tracing::warn!(error = %e, "cannot note the refused update");
    }
    report_problem(memory, outbox);
}

/// Tells the server of an update that did not happen, once.
fn report_problem(memory: &Memory, outbox: &Outbox) {
    match memory.take_unreported() {
        Ok(Some(problem)) => outbox.push(UpdateProblem {
            kind: match problem.kind {
                Kind::RolledBack => update_problem::Kind::RolledBack,
                Kind::Refused => update_problem::Kind::Refused,
            }
            .into(),
            version: problem.version,
            reason: problem.reason,
        }),
        Ok(None) => {}
        Err(e) => tracing::warn!(error = %e, "cannot read what happened before"),
    }
}
