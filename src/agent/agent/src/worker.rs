// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The part of an agent that does its work: it holds the connection, reports
//! and looks after updates.

use std::{
    io::{self, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use link::{Event, Identity, Link, Outbox, Queues, share_of};
use service::Places;
use signing::{
    PublicKey, Role,
    manifest::{System, Version},
};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::{JoinError, JoinHandle, spawn_blocking},
    time::{MissedTickBehavior, interval, sleep},
};
use update::{Kind, Memory, Updater, staged};
use wire::{
    CommandKey, CommandKeyTrusted, CommandRefused, Facts, Message, Policy, PolicyApplied,
    UpdateProblem, Welcome, command_refused, server_message::Body, update_problem,
};

use crate::{
    Agent, Commands, Monitoring, News, Sessions,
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
        looking: None,
        anyway: false,
        policy: watch::Sender::new(load_policy(&policy_file(places, agent.service.program))),
        revoked: watch::Sender::new(false),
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
    /// The facts, while they are looked up. Nothing waits for that: it may
    /// take however long the system does.
    looking: Option<JoinHandle<Facts>>,
    /// The next ones are sent even if they are the same.
    anyway: bool,
    policy: watch::Sender<Option<Policy>>,
    revoked: watch::Sender<bool>,
    updating: bool,
}

/// Each agent keeps its own: they are told separately.
fn policy_file(places: &Places, program: &str) -> PathBuf {
    places.state.join(format!("{program}.policy"))
}

/// The policy as it was last applied, to go on with while the server cannot
/// be reached.
fn load_policy(file: &Path) -> Option<Policy> {
    let bytes = std::fs::read(file).ok()?;
    Policy::decode(&*bytes)
        .inspect_err(|e| tracing::warn!(error = %e, "cannot read the stored policy"))
        .ok()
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

/// Resolves while nothing is under way.
async fn idle(busy: &[watch::Sender<bool>]) {
    while let Some(b) = busy.iter().find(|b| *b.borrow()) {
        let _ = b.subscribe().wait_for(|b| !*b).await;
    }
}

/// What was looked up; never, while nothing is.
async fn looked_up<T>(looking: &mut Option<JoinHandle<T>>) -> Result<T, JoinError> {
    let Some(task) = looking else {
        return std::future::pending().await;
    };
    let found = task.await;
    *looking = None;
    found
}

impl Worker<'_> {
    async fn work(mut self) {
        let (events, mut news) = mpsc::unbounded_channel();
        let keeps = self.agent.monitor.is_some() || !self.agent.commands.is_empty();
        let queues = keeps.then(|| Queues::open(&self.places.state));
        let link = Link {
            role: self.agent.role,
            version: self.updater.version.to_string(),
            identity_file: self.places.identity(),
            outbox: self.outbox.clone(),
            queues: queues.clone(),
            events,
        };
        let (stop, stopped) = watch::channel(false);
        let connection = tokio::spawn(link.run(stopped));
        let (tell, news_for_monitor) = mpsc::unbounded_channel();
        let mut work = Vec::new();
        let mut command = Vec::new();
        let mut busy = Vec::new();
        let patched = watch::Sender::new(None);
        let connected = watch::Sender::new(false);
        for (commands, queues) in self.agent.commands.iter().zip(queues.iter().cycle()) {
            let (said, messages) = mpsc::unbounded_channel();
            command.push(said);
            busy.push(watch::Sender::new(false));
            work.push(tokio::spawn(commands(Commands {
                outbox: self.outbox.clone(),
                queues: queues.clone(),
                state: self.places.state.clone(),
                identity: self.places.identity(),
                version: self.updater.version.to_string(),
                policy: self.policy.subscribe(),
                revoked: self.revoked.subscribe(),
                connected: connected.subscribe(),
                messages,
                patched: patched.clone(),
                busy: busy[busy.len() - 1].clone(),
            })));
        }
        if let Some(sessions) = self.agent.sessions {
            let (said, messages) = mpsc::unbounded_channel();
            command.push(said);
            busy.push(watch::Sender::new(false));
            work.push(tokio::spawn(sessions(Sessions {
                outbox: self.outbox.clone(),
                state: self.places.state.clone(),
                identity: self.places.identity(),
                version: self.updater.version.to_string(),
                policy: self.policy.subscribe(),
                revoked: self.revoked.subscribe(),
                messages,
                busy: busy[busy.len() - 1].clone(),
            })));
        }
        if let Some((monitor, queues)) = self.agent.monitor.zip(queues) {
            work.push(tokio::spawn(monitor(Monitoring {
                outbox: self.outbox.clone(),
                queues,
                state: self.places.state.clone(),
                policy: self.policy.subscribe(),
                patched: patched.subscribe(),
                news: news_for_monitor,
            })));
        }
        // An update that is ready.
        let mut ready: Option<Version> = None;
        let mut leaving = false;
        let (update, mut updated) = mpsc::unbounded_channel();
        let mut look = interval(LOOK_EVERY);
        look.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let end = end_of_input();
        tokio::pin!(end);
        loop {
            tokio::select! {
                _ = &mut end => break,
                event = news.recv() => match event {
                    Some(Event::Connected(welcome)) => {
                        self.revoked.send_if_modified(|r| std::mem::replace(r, false));
                        self.connected(&welcome, &update);
                        let _ = tell.send(News::Connected);
                        connected.send_replace(true);
                    }
                    Some(Event::Revoked) => {
                        self.revoked.send_if_modified(|r| !std::mem::replace(r, true));
                    }
                    Some(Event::Disconnected) => {
                        let _ = tell.send(News::Disconnected);
                        connected.send_replace(false);
                    }
                    Some(Event::Message(Body::Policy(policy))) => self.apply(policy),
                    Some(Event::Message(Body::CommandKey(key))) => self.trust(&key),
                    Some(Event::Message(Body::Stream(s))) => {
                        let _ = tell.send(News::Stream(s.interval_seconds));
                    }
                    Some(Event::Message(Body::InventoryWanted(_))) => {
                        let _ = tell.send(News::InventoryWanted);
                    }
                    // About to be replaced: the server says it again.
                    Some(Event::Message(_)) if leaving => {}
                    Some(Event::Message(body)) => {
                        for said in &command {
                            let _ = said.send(body.clone());
                        }
                    }
                    None => break,
                },
                () = idle(&busy), if ready.is_some() => {
                    // The supervisor ends this process now.
                    if let Some(version) = ready.take() {
                        leaving = true;
                        say(&format!("{UPDATE}{version}"));
                    }
                }
                _ = look.tick() => self.look_up(),
                facts = looked_up(&mut self.looking) => {
                    if let Ok(facts) = facts {
                        self.report(facts);
                    }
                }
                version = updated.recv() => {
                    ready = version.flatten();
                    self.updating = ready.is_some();
                }
            }
        }
        for work in work {
            work.abort();
            // Dropped here, it ends what it runs.
            let _ = work.await;
        }
        stop.send_replace(true);
        let _ = connection.await;
    }

    /// Says which key this device takes commands from.
    fn say_trusted(&self, key: Option<PublicKey>) {
        if self.agent.role == Role::Rmm {
            self.outbox.push(CommandKeyTrusted {
                public_key: key.map(|k| k.to_bytes().to_vec()).unwrap_or_default(),
            });
        }
    }

    /// Takes on the server's command key, if it may.
    fn trust(&self, sent: &CommandKey) {
        match Identity::trust(&self.places.identity(), sent, link::clock_ms() / 1000) {
            Ok(key) => {
                tracing::info!("commands are taken from the server's key");
                self.say_trusted(Some(key));
            }
            Err(reason) => {
                tracing::error!(reason, "refused a command key");
                self.outbox.push(CommandRefused {
                    purpose: command_refused::Purpose::CommandKey.into(),
                    id: String::new(),
                    reason,
                });
            }
        }
    }

    /// Takes on a policy and says so.
    fn apply(&self, policy: Policy) {
        let file = policy_file(self.places, self.agent.service.program);
        if self.policy.borrow().as_ref() != Some(&policy) {
            // Unwritten it still applies, until the next start.
            if let Err(e) = link::write_private(&file, &policy.encode_to_vec()) {
                tracing::warn!(error = %e, "cannot store the policy");
            }
            tracing::info!(version = policy.version, "a new policy applies");
        }
        self.outbox.push(PolicyApplied {
            version: policy.version,
            remote_access: policy.remote_access,
        });
        self.policy.send_replace(Some(policy));
    }

    /// Has the facts looked up, unless they are already.
    fn look_up(&mut self) {
        if self.looking.is_none() {
            self.looking = self.agent.facts.map(spawn_blocking);
        }
    }

    /// Sends the facts if they changed, or in any case after connecting.
    fn report(&mut self, mut facts: Facts) {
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
        if std::mem::take(&mut self.anyway) || self.reported.as_ref() != Some(&facts) {
            self.outbox.push(facts.clone());
            self.reported = Some(facts);
        }
    }

    fn connected(&mut self, welcome: &Welcome, update: &mpsc::UnboundedSender<Option<Version>>) {
        if let Err(e) = self.memory.connected(self.updater.version) {
            tracing::warn!(error = %e, "cannot note the connection");
        }
        say(CONNECTED);
        match Identity::load(&self.places.identity()) {
            Ok(identity) => self.say_trusted(identity.command_key),
            Err(e) => tracing::warn!(error = %e, "cannot read which command key to trust"),
        }
        self.anyway = true;
        self.look_up();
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
