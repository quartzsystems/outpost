// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Keeping a device's operating system up to date: it finds out what the
//! device needs, and downloads, installs and restarts when the update policy
//! says so, connected or not, or when a person asks.
//!
//! One thing at a time, on a thread of its own, for the system's updater
//! blocks. A task and an install never run together: both need the turn.
//! While the policy's automation is on, what the system's updater does by
//! itself is Outpost's to say; when it ends, all of that is put back
//! ([`updates::Record`]).

mod plan;
mod report;
mod store;
mod work;

use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use agent::Patched;
use jiff::tz::TimeZone;
use link::{Identity, Outbox, Queues};
use patching::{Settings, State};
use signing::{Command, Purpose};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot, watch},
    task::{JoinHandle, spawn_blocking},
    time::{MissedTickBehavior, interval, sleep},
};
use updates::{Applied, Failure, Found, Outcome, Record, Update, UpdateId, Updater};
use wire::{
    CommandRefused, Message as _, MissingUpdate, PatchingState, Policy, UpdatePolicyContent,
    UpdateProgress, command_refused, update_progress,
};

use crate::{
    plan::{Applies, Now},
    report::Report,
    store::{Kept, Store},
    work::{Fetching, Gate, Installing, Journal, Step, Why},
};

/// How often the clock is looked at.
const TICK: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 5 });
/// How often the system is asked whether it waits for a restart, in seconds.
const LOOK_EVERY: i64 = 60;
/// How often the system's settings are looked at, for others change them too;
/// and how soon again when that failed.
const SETTLE_EVERY: i64 = 3600;
const SETTLE_AGAIN: i64 = 60;
/// After a start the system has better things to do than to assess.
const AFTER_START: i64 = 120;
/// How often to try to find out what became of an install that was
/// interrupted, a minute apart.
const RESOLVE_TRIES: u32 = 5;

/// What the work needs to know of the system it is on.
#[derive(Clone)]
pub struct System {
    /// `None` where Outpost cannot work with its updates.
    pub updater: Option<Arc<dyn Updater>>,
    /// When it started, in seconds since 1970.
    pub started: Arc<dyn Fn() -> i64 + Send + Sync>,
    /// Whether anybody is signed in.
    pub signed_in: Arc<dyn Fn() -> bool + Send + Sync>,
}

impl System {
    pub fn this() -> Self {
        Self {
            updater: updates::system(),
            started: Arc::new(|| facts::last_restart().unwrap_or(0)),
            signed_in: Arc::new(facts::signed_in),
        }
    }
}

/// What a person asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum What {
    Assess,
    /// Install everything the policy would.
    InstallAll,
    Install(Vec<UpdateId>),
    /// Restart the device, now.
    Restart,
}

/// What came of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Succeeded(String),
    Failed(String),
    Skipped(String),
    Cancelled,
}

#[derive(Debug)]
pub struct Order {
    pub run: String,
    pub what: What,
    pub done: oneshot::Sender<Answer>,
}

#[derive(Debug)]
pub enum Message {
    Policy(wire::UpdatePolicy),
    ReportWanted,
    /// The sender has the turn while this lasts.
    Order(Order),
    /// Do not go on with this run.
    Stop(String),
}

/// What it works with.
pub struct With {
    pub system: System,
    pub outbox: Outbox,
    pub queues: Queues,
    /// The agent's directory; this keeps to its own in it.
    pub state: PathBuf,
    /// `device.toml`.
    pub identity: PathBuf,
    /// Says something whenever the device is connected.
    pub policy: watch::Receiver<Option<Policy>>,
    /// The device was archived.
    pub revoked: watch::Receiver<bool>,
    /// Whoever has this runs a task or installs.
    pub turn: Arc<Semaphore>,
    pub messages: mpsc::UnboundedReceiver<Message>,
    /// How the updates stand, for the checks that ask.
    pub patched: watch::Sender<Option<Patched>>,
    /// Whether the agent should not be replaced now.
    pub busy: watch::Sender<bool>,
}

fn now() -> Now {
    Now::new(link::clock_ms() / 1000, TimeZone::system())
}

/// Never ends.
pub async fn patcher(with: With) {
    let directory = updates::record_directory(&with.state);
    let store = loop {
        match Store::open(directory.clone()) {
            Ok(store) => break store,
            Err(e) => tracing::error!(error = %e, "cannot keep what is known of the updates"),
        }
        sleep(Duration::from_secs(60)).await;
    };
    Patcher::new(with, store).run().await;
}

/// What is being done.
enum Op {
    Look,
    Settle,
    Assess,
    Fetch,
    Install(Installs),
    Restart(Option<oneshot::Sender<Answer>>),
}

/// How installing goes.
struct Installs {
    asked: Vec<UpdateId>,
    /// Who waits for it, if it is not the policy.
    order: Option<(String, oneshot::Sender<Answer>)>,
    begun: HashSet<UpdateId>,
    installed: usize,
    restart_needed: bool,
    /// Title and reason.
    failed: Vec<(String, String)>,
}

enum Done {
    Looked(Result<bool, Failure>),
    Applied(Result<Applied, Failure>),
    Restored(Result<bool, Failure>),
    Assessed(Result<Vec<Found>, Failure>),
    /// Fetched or installed.
    Worked(Result<(), Failure>),
    Restarted(Result<(), Failure>),
}

struct Running {
    op: Op,
    end: JoinHandle<Done>,
    /// Held until it is over.
    _turn: Option<OwnedSemaphorePermit>,
}

struct Patcher {
    with: With,
    store: Store,
    record: Record,
    journal: Arc<Journal>,
    gate: Arc<Gate>,
    kept: Kept,
    policy: Applies,
    found: Option<Vec<Found>>,
    report: Option<Report>,
    /// By the device's id: its own time of day for assessments.
    offset: i64,
    running: Option<Running>,
    orders: VecDeque<Order>,
    steps: (mpsc::UnboundedSender<Step>, mpsc::UnboundedReceiver<Step>),
    progress: Option<UpdateProgress>,
    said: Option<PatchingState>,
    held: Vec<String>,
    settings_problem: String,
    /// When to look at the settings and at the system next.
    settle_at: i64,
    look_at: i64,
    /// Assess as soon as possible, also without a policy.
    must_assess: bool,
    /// Installs of an earlier life of this agent are not accounted for.
    unresolved: bool,
    resolve_at: i64,
    resolve_tries: u32,
}

async fn ended(running: &mut Option<Running>) -> (Op, Option<Done>) {
    let Some(r) = running else {
        return std::future::pending().await;
    };
    let done = (&mut r.end)
        .await
        .inspect_err(|e| tracing::error!(error = %e, "working with the updates failed"))
        .ok();
    match running.take() {
        Some(r) => (r.op, done),
        None => std::future::pending().await,
    }
}

/// What an update is called for people.
fn name(update: &Update) -> String {
    update
        .kb
        .map_or_else(|| update.title.clone(), |kb| kb.to_string())
}

fn updates(n: usize) -> String {
    format!("{n} update{}", if n == 1 { "" } else { "s" })
}

impl Installs {
    fn answer(&self) -> Answer {
        let restart = if self.restart_needed {
            "; the device needs a restart"
        } else {
            ""
        };
        match &self.failed[..] {
            [] if self.installed == 0 => Answer::Succeeded("nothing had to be installed".into()),
            [] => Answer::Succeeded(format!("{} installed{restart}", updates(self.installed))),
            failed => {
                let (name, why) = &failed[0];
                Answer::Failed(format!(
                    "{} failed, {} installed{restart}; {name}: {why}",
                    updates(failed.len()),
                    self.installed
                ))
            }
        }
    }
}

impl Patcher {
    fn new(with: With, store: Store) -> Self {
        let journal = Arc::new(Journal::open(store.clone()));
        let policy = store
            .policy()
            .and_then(|p| read_policy(&p).ok())
            .unwrap_or_default();
        let found = store.found();
        let offset = Identity::load(&with.identity).map_or(0, |i| plan::offset(&i.device_id));
        Self {
            record: Record::new(store.directory()),
            gate: Arc::new(Gate {
                policy: policy.clone().into(),
                ..Gate::default()
            }),
            kept: store.kept(),
            report: found.as_deref().map(Report::new),
            found,
            offset,
            policy,
            running: None,
            orders: VecDeque::new(),
            steps: mpsc::unbounded_channel(),
            progress: None,
            said: None,
            held: Vec::new(),
            settings_problem: String::new(),
            settle_at: 0,
            look_at: 0,
            must_assess: false,
            unresolved: !journal.open_ones().is_empty(),
            resolve_at: 0,
            resolve_tries: 0,
            journal,
            store,
            with,
        }
    }

    async fn run(mut self) {
        let mut tick = interval(TICK);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            self.begin();
            let busy = !self.orders.is_empty()
                || matches!(
                    self.running.as_ref().map(|r| &r.op),
                    Some(Op::Install(_) | Op::Settle | Op::Restart(_))
                );
            self.with
                .busy
                .send_if_modified(|b| std::mem::replace(b, busy) != busy);
            self.say(false);
            self.tell_checks();
            tokio::select! {
                // What a step says comes before that all of them are over.
                biased;
                Some(step) = self.steps.1.recv() => self.step(step),
                (op, done) = ended(&mut self.running) => self.over(op, done),
                message = self.with.messages.recv() => match message {
                    Some(message) => self.heard(message),
                    None => return,
                },
                Ok(()) = self.with.revoked.changed() => self.revoked(),
                Ok(()) = self.with.policy.changed() => {
                    self.say(true);
                    if let Some(report) = &self.report {
                        self.with.outbox.push(report.hash());
                    }
                }
                _ = tick.tick() => {}
            }
        }
    }

    fn heard(&mut self, message: Message) {
        match message {
            Message::Policy(p) => self.take_policy(&p),
            Message::ReportWanted => {
                for part in self.report.iter().flat_map(Report::parts) {
                    self.with.outbox.push(part);
                }
                // Which of them are missing: the server may have learned of
                // them only now.
                self.say(true);
            }
            Message::Order(order) => {
                if self.with.system.updater.is_some() {
                    self.orders.push_back(order);
                } else {
                    let _ = order.done.send(Answer::Skipped(
                        "patching is not available for this system yet".into(),
                    ));
                }
            }
            Message::Stop(run) => {
                if let Some(at) = self.orders.iter().position(|o| o.run == run) {
                    if let Some(order) = self.orders.remove(at) {
                        let _ = order.done.send(Answer::Cancelled);
                    }
                } else if let Some(Running {
                    op: Op::Install(i), ..
                }) = &self.running
                    && i.order.as_ref().is_some_and(|(r, _)| *r == run)
                {
                    // The one under way is finished.
                    self.gate.stop.store(true, Ordering::Relaxed);
                }
            }
        }
    }

    fn take_policy(&mut self, sent: &wire::UpdatePolicy) {
        match self.check_policy(sent) {
            Ok(policy) => {
                if let Err(e) = self.store.keep_policy(Some(sent)) {
                    tracing::warn!(error = %e, "cannot store the update policy");
                }
                tracing::info!(version = policy.version, "an update policy applies");
                self.apply(policy);
            }
            Err(reason) => {
                tracing::error!(reason, "refused an update policy");
                self.with.outbox.push(CommandRefused {
                    purpose: command_refused::Purpose::UpdatePolicy.into(),
                    id: sent.version.to_string(),
                    reason,
                });
            }
        }
    }

    fn check_policy(&self, sent: &wire::UpdatePolicy) -> Result<Applies, String> {
        let identity = Identity::load(&self.with.identity).map_err(|e| e.to_string())?;
        let key = identity
            .command_key
            .ok_or("this device does not know the server's command key")?;
        Command {
            purpose: Purpose::UpdatePolicy,
            device_id: &identity.device_id,
            id: &sent.version.to_string(),
            expires_at: sent.expires_at,
            content: &sent.content,
        }
        .verify(&key, &sent.signature, link::clock_ms() / 1000)
        .map_err(|e| e.to_string())?;
        read_policy(sent)
    }

    fn apply(&mut self, policy: Applies) {
        // An install that has not started heeds it already.
        *self.gate.policy() = policy.clone();
        self.policy = policy;
        self.settle_at = 0;
        self.review();
    }

    /// Outpost has nothing to do with this device any more.
    fn revoked(&mut self) {
        if !*self.with.revoked.borrow_and_update() {
            return;
        }
        if let Err(e) = self.store.keep_policy(None) {
            tracing::warn!(error = %e, "cannot forget the update policy");
        }
        self.apply(Applies::default());
    }

    fn review(&mut self) {
        // While they are being installed, none is missing for that.
        if matches!(self.running.as_ref().map(|r| &r.op), Some(Op::Install(_))) {
            return;
        }
        let mut kept = self.kept.clone();
        plan::review(
            &mut kept.wanted,
            &self.policy,
            self.found.as_deref().unwrap_or_default(),
            &now(),
        );
        self.keep(kept);
    }

    fn keep(&mut self, kept: Kept) {
        if self.kept != kept {
            self.store.keep(&kept);
            self.kept = kept;
        }
    }

    fn change(&mut self, change: impl FnOnce(&mut Kept)) {
        let mut kept = self.kept.clone();
        change(&mut kept);
        self.keep(kept);
    }

    /// Tells the server how things stand if that is new, or in any case.
    fn say(&mut self, anyway: bool) {
        let state = self.state();
        if anyway || self.said.as_ref() != Some(&state) {
            self.with.outbox.push(state.clone());
            self.said = Some(state);
        }
    }

    fn next_assessment(&self, at: i64) -> i64 {
        if self.policy.settings.is_none() {
            return 0;
        }
        plan::assessment(self.kept.tried_at, self.kept.failed_at > 0, self.offset, at)
    }

    fn state(&self) -> PatchingState {
        if self.with.system.updater.is_none() {
            return PatchingState {
                policy_version: self.policy.version,
                ..PatchingState::default()
            };
        }
        let now = now();
        let times = plan::times(&self.policy, &now);
        let k = &self.kept;
        let pending = k.restart_pending_since > 0;
        PatchingState {
            available: true,
            policy_version: self.policy.version,
            automation: self.record.exists(),
            restored_at: k.restored_at,
            held: self.held.clone(),
            settings_problem: self.settings_problem.clone(),
            assessed_at: k.assessed_at,
            assessment_failed_at: k.failed_at,
            error_code: k.error_code,
            error: k.error.clone(),
            restart_pending_since: k.restart_pending_since,
            next_assessment_at: self.next_assessment(now.at),
            next_download_at: times.download,
            next_install_at: times.install,
            next_feature_install_at: times.feature_install,
            next_restart_at: if pending { times.restart } else { 0 },
            missing: k
                .wanted
                .iter()
                .filter_map(|(id, w)| {
                    Some(MissingUpdate {
                        id: id.clone(),
                        since: w.missing_since?,
                    })
                })
                .collect(),
            progress: self.progress.clone(),
        }
    }

    /// Where Outpost cannot work with the updates, none is missing.
    fn tell_checks(&self) {
        let since = self.kept.wanted.values().filter_map(|w| w.missing_since);
        let patched = Some(Patched {
            missing: since.clone().count(),
            missing_since: since.min().unwrap_or(0),
            restart_pending_since: self.kept.restart_pending_since,
        });
        self.with
            .patched
            .send_if_modified(|p| std::mem::replace(p, patched) != patched);
    }

    /// Starts what is due, if nothing is under way.
    fn begin(&mut self) {
        let Some(updater) = self.with.system.updater.clone() else {
            return;
        };
        if self.running.is_some() {
            return;
        }
        self.review();
        let now = now();
        if now.at >= self.settle_at || self.settle_at > now.at + SETTLE_EVERY {
            return self.settle(updater, now.at);
        }
        if self.unresolved && (now.at >= self.resolve_at || self.resolve_at > now.at + 60) {
            return self.assess(updater, now.at);
        }
        if let Some(order) = self.orders.pop_front()
            && self.start_order(&updater, order, now.at)
        {
            return;
        }
        if now.at >= self.look_at || self.look_at > now.at + LOOK_EVERY {
            self.look_at = now.at + LOOK_EVERY;
            return self.work(Op::Look, None, move || {
                Done::Looked(updater.restart_pending())
            });
        }
        // While it is unknown what became of the last ones, none is started.
        if self.unresolved {
            return;
        }
        let started = (self.with.system.started)();
        let restarted = self.kept.tried_at > 0
            && self.kept.tried_at < started
            && now.at >= started + AFTER_START;
        if self.must_assess
            || (self.policy.settings.is_some()
                && (restarted || now.at >= self.next_assessment(now.at)))
        {
            return self.assess(updater, now.at);
        }
        self.scheduled(updater, &now);
    }

    /// What the policy has done now.
    fn scheduled(&mut self, updater: Arc<dyn Updater>, now: &Now) {
        let found = self.found.as_deref().unwrap_or_default();
        let wanted = &self.kept.wanted;
        let due = plan::installs(&self.policy, wanted, found, now);
        if !due.is_empty() {
            if let Ok(turn) = self.with.turn.clone().try_acquire_owned() {
                self.install(&updater, due, Why::Schedule, None, Some(turn));
            }
            return;
        }
        let due = plan::downloads(&self.policy, wanted, found, now);
        if !due.is_empty() {
            let mut watch = Fetching {
                gate: self.gate.clone(),
                steps: self.steps.0.clone(),
                updates: self.known(&due),
            };
            self.gate.stop.store(false, Ordering::Relaxed);
            self.progress = progress(update_progress::Kind::Downloading, due.len());
            self.change(|k| {
                for id in &due {
                    if let Some(w) = k.wanted.get_mut(&id.id) {
                        w.fetched_at = now.at;
                    }
                }
            });
            return self.work(Op::Fetch, None, move || {
                Done::Worked(updater.download(&due, &mut watch))
            });
        }
        if self.kept.restart_pending_since > 0
            && plan::restart(&self.policy, self.kept.restarted_at, now, || {
                (self.with.system.signed_in)()
            })
            && let Ok(turn) = self.with.turn.clone().try_acquire_owned()
        {
            tracing::info!("restarting the device for its updates");
            self.restart(updater, None, Some(turn));
        }
    }

    /// False if there was nothing to do for it, or it has to wait.
    fn start_order(&mut self, updater: &Arc<dyn Updater>, order: Order, at: i64) -> bool {
        match (&order.what, &self.found) {
            (What::Restart, _) => {
                self.restart(updater.clone(), Some(order.done), None);
                return true;
            }
            (What::Assess, _) | (_, None) => {
                self.orders.push_front(order);
                self.assess(updater.clone(), at);
                return true;
            }
            _ => {}
        }
        let found = self.found.as_deref().unwrap_or_default();
        let needed = found.iter().filter(|f| f.state == State::Needed);
        let (ids, why): (Vec<UpdateId>, Why) = match &order.what {
            What::Install(ids) => (
                needed
                    .filter(|f| ids.contains(&f.update.id))
                    .map(|f| f.update.id.clone())
                    .collect(),
                Why::These(order.run.clone()),
            ),
            _ => (
                needed
                    .filter(|f| self.policy.deploys(&f.update))
                    .map(|f| f.update.id.clone())
                    .collect(),
                Why::All(order.run.clone()),
            ),
        };
        if ids.is_empty() {
            let _ = order
                .done
                .send(Answer::Succeeded("nothing had to be installed".into()));
            return false;
        }
        self.install(updater, ids, why, Some((order.run, order.done)), None);
        true
    }

    fn known(&self, ids: &[UpdateId]) -> HashMap<UpdateId, Update> {
        self.found
            .iter()
            .flatten()
            .filter(|f| ids.contains(&f.update.id))
            .map(|f| (f.update.id.clone(), f.update.clone()))
            .collect()
    }

    /// Has a thread do something.
    fn work(
        &mut self,
        op: Op,
        turn: Option<OwnedSemaphorePermit>,
        work: impl FnOnce() -> Done + Send + 'static,
    ) {
        self.running = Some(Running {
            op,
            end: spawn_blocking(work),
            _turn: turn,
        });
    }

    fn settle(&mut self, updater: Arc<dyn Updater>, at: i64) {
        self.settle_at = at + SETTLE_EVERY;
        let record = self.record.clone();
        let system = self.policy.automation().map(|s| s.system);
        self.work(Op::Settle, None, move || match system {
            Some(system) => Done::Applied(record.apply(&*updater, system)),
            None => Done::Restored(record.restore(&*updater)),
        });
    }

    fn assess(&mut self, updater: Arc<dyn Updater>, at: i64) {
        self.must_assess = false;
        self.change(|k| k.tried_at = at);
        self.progress = progress(update_progress::Kind::Assessing, 0);
        self.work(Op::Assess, None, move || Done::Assessed(updater.assess()));
    }

    fn install(
        &mut self,
        updater: &Arc<dyn Updater>,
        ids: Vec<UpdateId>,
        why: Why,
        order: Option<(String, oneshot::Sender<Answer>)>,
        turn: Option<OwnedSemaphorePermit>,
    ) {
        let mut watch = Installing {
            gate: self.gate.clone(),
            journal: self.journal.clone(),
            queues: self.with.queues.clone(),
            steps: self.steps.0.clone(),
            updates: self.known(&ids),
            why,
            current: None,
        };
        self.gate.stop.store(false, Ordering::Relaxed);
        self.progress = progress(update_progress::Kind::Installing, ids.len());
        let installs = Installs {
            asked: ids.clone(),
            order,
            begun: HashSet::new(),
            installed: 0,
            restart_needed: false,
            failed: Vec::new(),
        };
        let updater = updater.clone();
        self.work(Op::Install(installs), turn, move || {
            Done::Worked(updater.install(&ids, &mut watch))
        });
    }

    fn restart(
        &mut self,
        updater: Arc<dyn Updater>,
        asked: Option<oneshot::Sender<Answer>>,
        turn: Option<OwnedSemaphorePermit>,
    ) {
        self.change(|k| k.restarted_at = now().at);
        self.progress = progress(update_progress::Kind::Restarting, 0);
        self.work(Op::Restart(asked), turn, move || {
            Done::Restarted(updater.restart())
        });
    }

    /// An update was begun or is over.
    fn step(&mut self, step: Step) {
        let id = match &step {
            Step::Begun(id) | Step::Over(id, _) => id.clone(),
        };
        let found = self.found.iter_mut().flatten().find(|f| f.update.id == id);
        let installs = match self.running.as_mut().map(|r| &mut r.op) {
            Some(Op::Install(i)) => Some(i),
            _ => None,
        };
        match step {
            Step::Begun(_) => {
                if let (Some(p), Some(f)) = (&mut self.progress, &found) {
                    p.title.clone_from(&f.update.title);
                }
                if let Some(i) = installs {
                    i.begun.insert(id.clone());
                    self.change(|k| {
                        if let Some(w) = k.wanted.get_mut(&id.id) {
                            w.tried_at = link::clock_ms() / 1000;
                        }
                    });
                }
            }
            Step::Over(_, result) => {
                if let Some(p) = &mut self.progress {
                    p.done += 1;
                }
                match (installs, result) {
                    (Some(i), Ok(Outcome::Done { restart_needed })) => {
                        i.installed += 1;
                        i.restart_needed |= restart_needed;
                        if let Some(f) = found {
                            f.state = if restart_needed {
                                State::RestartNeeded
                            } else {
                                State::Installed
                            };
                        }
                    }
                    (Some(i), Err(e)) => {
                        let name = found.map_or_else(|| id.to_string(), |f| name(&f.update));
                        i.failed.push((name, e.text));
                    }
                    (None, Ok(Outcome::Done { .. })) => {
                        if let Some(f) = found {
                            f.downloaded = true;
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn over(&mut self, op: Op, done: Option<Done>) {
        // It may have said something since the last look.
        self.running = None;
        self.progress = None;
        let at = now().at;
        match (op, done) {
            (Op::Look, Some(Done::Looked(Ok(pending)))) => self.pending(pending, at),
            (Op::Look, Some(Done::Looked(Err(e)))) => {
                tracing::warn!(error = %e, "cannot tell whether a restart is pending");
            }
            (Op::Settle, done) => self.settled(done, at),
            (Op::Assess, done) => self.assessed(
                match done {
                    Some(Done::Assessed(result)) => result,
                    _ => Err(Failure::new(0, "the agent failed while it assessed")),
                },
                at,
            ),
            (Op::Install(installs), done) => self.installed(installs, done, at),
            (Op::Restart(asked), done) => {
                let answer = match done {
                    Some(Done::Restarted(Ok(()))) => {
                        self.progress = progress(update_progress::Kind::Restarting, 0);
                        Answer::Succeeded(String::new())
                    }
                    Some(Done::Restarted(Err(e))) => Answer::Failed(e.text),
                    _ => Answer::Failed("the agent failed while it restarted the device".into()),
                };
                if let Answer::Failed(why) = &answer {
                    tracing::error!(why, "cannot restart the device");
                }
                if let Some(asked) = asked {
                    let _ = asked.send(answer);
                }
            }
            _ => {}
        }
    }

    fn pending(&mut self, pending: bool, at: i64) {
        self.change(|k| {
            if !pending {
                k.restart_pending_since = 0;
            } else if k.restart_pending_since == 0 || k.restart_pending_since > at {
                k.restart_pending_since = at;
            }
        });
    }

    fn settled(&mut self, done: Option<Done>, at: i64) {
        let failure = match done {
            Some(Done::Applied(Ok(applied))) => {
                if applied.changed {
                    tracing::info!("the system's own updating is set as the policy says");
                }
                self.held = applied.held.iter().map(|s| s.name().to_owned()).collect();
                self.change(|k| k.restored_at = 0);
                None
            }
            Some(Done::Restored(Ok(restored))) => {
                self.held.clear();
                if restored {
                    tracing::info!("the system manages its own updates again");
                    self.change(|k| k.restored_at = at);
                }
                None
            }
            Some(Done::Applied(Err(e)) | Done::Restored(Err(e))) => Some(e.text),
            _ => Some("the agent failed while it changed them".into()),
        };
        if let Some(why) = &failure {
            tracing::error!(why, "cannot change how the system updates itself");
            // Unless there is a new policy already.
            if self.settle_at > 0 {
                self.settle_at = at + SETTLE_AGAIN;
            }
        }
        self.settings_problem = failure.unwrap_or_default();
    }

    fn assessed(&mut self, result: Result<Vec<Found>, Failure>, at: i64) {
        // Those of the installs the system knows nothing of are not left open
        // for ever.
        let known = result.as_ref().ok();
        if self.unresolved {
            self.resolve_tries += 1;
            self.resolve_at = at + 60;
            if known.is_some() || self.resolve_tries >= RESOLVE_TRIES {
                self.resolve(known.map(Vec::as_slice));
            }
        }
        let answer = match &result {
            Ok(found) => {
                let needed = found.iter().filter(|f| f.state == State::Needed).count();
                Answer::Succeeded(format!("the device needs {}", updates(needed)))
            }
            Err(e) => Answer::Failed(e.text.clone()),
        };
        // Whoever asked to assess has it; whoever wants to install needs a
        // list, and fails if there still is none.
        while let Some(first) = self.orders.front()
            && (first.what == What::Assess || (result.is_err() && self.found.is_none()))
            && first.what != What::Restart
        {
            if let Some(order) = self.orders.pop_front() {
                let _ = order.done.send(answer.clone());
            }
        }
        match result {
            Ok(found) => {
                tracing::info!(updates = found.len(), "the device is assessed");
                self.change(|k| {
                    k.assessed_at = at;
                    k.failed_at = 0;
                    k.error_code = 0;
                    k.error.clear();
                });
                self.store.keep_found(&found);
                let report = Report::new(&found);
                self.with.outbox.push(report.hash());
                self.report = Some(report);
                self.found = Some(found);
                self.review();
            }
            Err(e) => {
                tracing::warn!(error = %e, code = e.code, "cannot assess the device");
                self.change(|k| {
                    k.failed_at = at;
                    k.error_code = e.code;
                    k.error = e.text;
                });
            }
        }
        self.look_at = 0;
    }

    /// Says what became of the installs that were interrupted.
    fn resolve(&mut self, found: Option<&[Found]>) {
        for begun in self.journal.open_ones() {
            let id = wire::UpdateDetails::decode(&*begun.details)
                .ok()
                .and_then(|d| d.update);
            let state = found.and_then(|all| {
                let id = id.as_ref()?;
                all.iter()
                    .find(|f| f.update.id.id == id.id && f.update.id.revision == id.revision)
                    .map(|f| f.state)
            });
            let interrupted = Failure::new(0, "It was interrupted.");
            let end = match state {
                Some(State::Installed) => Ok(false),
                Some(State::RestartNeeded) => Ok(true),
                Some(State::Needed) | None => Err(&interrupted),
            };
            tracing::warn!(succeeded = end.is_ok(), "an install was interrupted");
            self.journal.over(&begun, end, &self.with.queues);
            // It is not begun again in the same span.
            if let Some(id) = id {
                self.change(|k| {
                    if let Some(w) = k.wanted.get_mut(&id.id) {
                        w.tried_at = w.tried_at.max(begun.at / 1000);
                    }
                });
            }
        }
        self.unresolved = false;
    }

    fn installed(&mut self, mut installs: Installs, done: Option<Done>, at: i64) {
        let failure = match done {
            Some(Done::Worked(Ok(()))) => None,
            Some(Done::Worked(Err(e))) => Some(e.text),
            _ => Some("the agent failed while it installed them".into()),
        };
        if installs.order.is_none() {
            // What was not begun although it still is due would be due again
            // at once, and for ever: it has to wait for the next span.
            let due = plan::installs(
                &self.policy,
                &self.kept.wanted,
                self.found.as_deref().unwrap_or_default(),
                &now(),
            );
            self.change(|k| {
                for id in due {
                    if installs.asked.contains(&id)
                        && !installs.begun.contains(&id)
                        && let Some(w) = k.wanted.get_mut(&id.id)
                    {
                        w.tried_at = at;
                    }
                }
            });
        }
        let stopped = self.gate.stop.swap(false, Ordering::Relaxed);
        if let Some(why) = failure {
            tracing::error!(why, "cannot install updates");
            installs.failed.push(("Windows Update".into(), why));
        }
        // Whatever it began without saying how that ended.
        self.unresolved = !self.journal.open_ones().is_empty();
        self.must_assess = true;
        let answer = installs.answer();
        if let Some((_, asked)) = installs.order {
            let _ = asked.send(if stopped && installs.failed.is_empty() {
                Answer::Cancelled
            } else {
                answer
            });
        }
    }
}

/// Nothing more is started for an agent that ends.
impl Drop for Patcher {
    fn drop(&mut self) {
        self.gate.stop.store(true, Ordering::Relaxed);
    }
}

#[allow(clippy::unnecessary_wraps)]
fn progress(kind: update_progress::Kind, total: usize) -> Option<UpdateProgress> {
    Some(UpdateProgress {
        kind: kind.into(),
        total: u32::try_from(total).unwrap_or(u32::MAX),
        ..UpdateProgress::default()
    })
}

fn read_policy(sent: &wire::UpdatePolicy) -> Result<Applies, String> {
    let content = UpdatePolicyContent::decode(&*sent.content).map_err(|e| e.to_string())?;
    let settings = if content.settings.is_empty() {
        None
    } else {
        let settings: Settings = serde_json::from_str(&content.settings)
            .map_err(|_| "this agent does not know everything the policy says")?;
        Some(settings.check().map_err(|e| e.to_string())?)
    };
    Ok(Applies {
        version: sent.version,
        settings,
        excluded: content.excluded.into_iter().collect(),
    })
}

#[cfg(test)]
mod tests;
