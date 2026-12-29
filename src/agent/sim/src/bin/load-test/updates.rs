// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Updates on all devices: every list and every install is stored once and
//! right, whatever becomes of the connections and the devices, and the pages
//! about them stay quick.

use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    fmt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use jiff::{Timestamp, ToSpan, tz::TimeZone};
use patching::{Classification, Mode, Repeat, Schedule, Settings, State, Status};
use serde_json::{Value, json};
use sim::{
    Connection, Device, Machine, Received, now_ms,
    updates::{details, report, update},
};
use tokio::{
    sync::Semaphore,
    task::spawn_blocking,
    time::{Instant, interval, sleep, sleep_until},
};
use wire::{
    HEARTBEAT_EVERY, Heartbeat, JobContents, MissingUpdate, PatchingState, PolicyApplied, Queue,
    Record, Records, RunState, SILENCE_LIMIT, UpdateClassification, UpdateInstall, UpdateProgress,
    UpdateReportHash, device_update, job_content, record, run_state::Kind, server_message::Body,
    update_install, update_progress,
};

use crate::{ALL_CONNECTED, Outcome, admin::Admin, check, enroll, lock};

/// Different updates in all, and those that each device needs and has.
const UPDATES: u32 = 20_000;
const NEEDED: u32 = 60;
const HAS: u32 = 400;
/// One in so many is excluded everywhere.
const EXCLUDED: u32 = 97;
/// Devices on which a person has two updates installed.
const BY_HAND: usize = 500;
/// From the click until the device begins.
const STARTS_WITHIN: Duration = Duration::from_secs(1);
/// For any page about updates.
const ANSWERS_WITHIN: Duration = Duration::from_millis(500);
/// Its autovacuum looks once a minute, and then needs a moment.
const STATISTICS_WITHIN: Duration = Duration::from_secs(90);
/// All lists are stored after this, though they never come at once in life.
const STORED_WITHIN: Duration = Duration::from_secs(300);
/// Two installs, or sixty of them, and a time away.
const HAND_WITHIN: Duration = Duration::from_secs(60);
const SPAN_WITHIN: Duration = Duration::from_secs(420);
/// From the last word of a device until the server's numbers follow.
const SETTLED_WITHIN: Duration = Duration::from_secs(30);
/// Records in one message.
const MOST: usize = 30;
const READERS: usize = 16;
const BROKE: i32 = -2_145_124_329;

/// Always the same for the same numbers, and looks like chance.
fn chance(n: u32, salt: u32) -> u32 {
    let mut x = (u64::from(n) << 32 | u64::from(salt)).wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    (x >> 40) as u32
}

/// The updates of device `n`, those it needs first.
fn updates_of(n: u32) -> impl Iterator<Item = u32> {
    // Without a common divisor with the number of updates, so none twice.
    (0..NEEDED + HAS).map(move |i| (n * 43 + i * 7) % UPDATES)
}

fn classification(u: u32) -> (Classification, UpdateClassification) {
    use UpdateClassification as W;
    match u % 20 {
        0 => (Classification::Drivers, W::Drivers),
        1 => (Classification::Tools, W::Tools),
        k => [
            (Classification::SecurityUpdates, W::SecurityUpdates),
            (Classification::CriticalUpdates, W::CriticalUpdates),
            (Classification::Updates, W::Updates),
            (Classification::FeaturePacks, W::FeaturePacks),
            (Classification::UpdateRollups, W::UpdateRollups),
            (Classification::FeatureUpdates, W::FeatureUpdates),
        ][k as usize % 6],
    }
}

/// Whether device `n` can never install it, and whether it then needs a
/// restart.
fn fails(n: u32, u: u32) -> bool {
    chance(n, u).is_multiple_of(20)
}
fn needs_restart(u: u32) -> bool {
    u.is_multiple_of(7)
}

/// How long it takes.
fn takes(n: u32, u: u32) -> Duration {
    Duration::from_millis(1000 + u64::from(chance(u, n) % 1500))
}

/// The policy, its span to install in open now or not.
fn settings(open: bool) -> Settings {
    let at = |hours: i64| {
        let at = Timestamp::now().saturating_add(hours.hours());
        at.map(|t| t.strftime("%H:%M").to_string())
            .unwrap_or_default()
    };
    let schedule = Schedule {
        repeat: Repeat::Daily,
        from: at(if open { -1 } else { 6 }),
        to: at(if open { 6 } else { 7 }),
    };
    let mut settings = Settings::new(false);
    settings.automation = true;
    for rule in &mut settings.rules {
        rule.mode = match rule.classification {
            Classification::Drivers => Mode::AssessmentOnly,
            Classification::Tools => Mode::DoNotDeploy,
            _ => Mode::Deploy,
        };
        if rule.schedule.is_some() {
            rule.schedule = Some(schedule.clone());
        }
    }
    settings.install = schedule;
    settings
}

/// An install a device has done.
struct Install {
    id: String,
    update: u32,
    by_hand: bool,
    succeeded: bool,
}

/// How a device ended up, by its own word.
struct Truth {
    id: String,
    has: BTreeMap<u32, State>,
    missing: HashSet<u32>,
    done: Vec<Install>,
}

impl Truth {
    fn statuses(&self, settings: &Settings) -> HashMap<u32, Status> {
        self.has
            .iter()
            .filter_map(|(u, state)| {
                let excluded = u.is_multiple_of(EXCLUDED);
                let missed = self.missing.contains(u);
                let of = classification(*u).0;
                let status = patching::status(Some(settings), of, *state, excluded, missed)?;
                Some((*u, status))
            })
            .collect()
    }
}

/// What all devices share.
#[derive(Default)]
struct Fleet {
    connected: AtomicUsize,
    /// Devices that go by a policy, and that see its span open.
    applied: AtomicUsize,
    opened: AtomicUsize,
    /// When a device got something to do from a person, by its number.
    asked: Mutex<HashMap<u32, Instant>>,
    ordered: AtomicUsize,
    lost: AtomicUsize,
    restarted: AtomicUsize,
    /// Those that have done all there is to do.
    done: Mutex<Vec<Truth>>,
    failure: Mutex<Option<String>>,
}

/// Records on the device's disk until the server has them.
struct Kept {
    queue: Queue,
    id: u64,
    sequence: u64,
    waiting: VecDeque<Record>,
    under_way: bool,
}

impl Kept {
    fn new(queue: Queue, n: u32) -> Self {
        Self {
            queue,
            id: u64::from(n) + 1,
            sequence: 0,
            waiting: VecDeque::new(),
            under_way: false,
        }
    }

    fn push(&mut self, body: record::Body) {
        self.sequence += 1;
        self.waiting.push_back(Record {
            sequence: self.sequence,
            body: Some(body),
        });
    }

    async fn send(&mut self, c: &mut Connection) -> Result<(), sim::Error> {
        if self.under_way || self.waiting.is_empty() {
            return Ok(());
        }
        self.under_way = true;
        c.send(Records {
            queue: self.queue.into(),
            queue_id: self.id,
            records: self.waiting.iter().take(MOST).cloned().collect(),
        })
        .await
    }

    fn acknowledged(&mut self, sequence: u64) {
        while self.waiting.front().is_some_and(|r| r.sequence <= sequence) {
            self.waiting.pop_front();
        }
        self.under_way = false;
    }
}

/// The install under way, on the device's disk.
struct Begun {
    id: String,
    update: u32,
    run: Option<String>,
    at_ms: i64,
    ends: Instant,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Leaves {
    /// It goes on without a connection.
    Lost,
    /// It stops in the middle.
    Restarts,
}

struct Pc {
    n: u32,
    device: Device,
    runs: Kept,
    installs: Kept,
    has: BTreeMap<u32, State>,
    missing: HashSet<u32>,
    missing_since: i64,
    policy: Option<(u64, Settings, HashSet<i32>)>,
    /// What is to be installed, and the run that asked for it.
    todo: VecDeque<(u32, Option<String>)>,
    begun: Option<Begun>,
    installs_begun: u32,
    /// Runs it has, with their state, and whether an install of one failed.
    orders: HashMap<String, Kind>,
    failed: HashSet<String>,
    done: Vec<Install>,
    /// The policy's span was open.
    opened: bool,
    is_done: bool,
    /// At how many installs it leaves, and why.
    leaving: Vec<(u32, Leaves)>,
    leaves_at: Option<(Instant, Leaves)>,
    said: Option<PatchingState>,
}

impl Pc {
    fn new(n: u32, device: Device) -> Self {
        let has = updates_of(n).enumerate();
        let has = has.map(|(i, u)| {
            let needed = i < NEEDED as usize;
            (
                u,
                if needed {
                    State::Needed
                } else {
                    State::Installed
                },
            )
        });
        let mut leaving = Vec::new();
        if n % 4 == 1 {
            leaving.push((1 + chance(n, 1) % 45, Leaves::Lost));
        }
        if n % 10 == 3 {
            leaving.push((1 + chance(n, 2) % 45, Leaves::Restarts));
        }
        Self {
            n,
            device,
            runs: Kept::new(Queue::Runs, n),
            installs: Kept::new(Queue::Installs, n),
            has: has.collect(),
            missing: HashSet::new(),
            missing_since: 0,
            policy: None,
            todo: VecDeque::new(),
            begun: None,
            installs_begun: 0,
            orders: HashMap::new(),
            failed: HashSet::new(),
            done: Vec::new(),
            opened: false,
            is_done: false,
            leaving,
            leaves_at: None,
            said: None,
        }
    }

    fn list(&self) -> Vec<wire::DeviceUpdate> {
        let state = |s: &State| match s {
            State::Needed => device_update::State::Needed,
            State::RestartNeeded => device_update::State::RestartNeeded,
            State::Installed => device_update::State::Installed,
        };
        let one = |(u, s): (&u32, &State)| update(details(*u, classification(*u).1), state(s));
        self.has.iter().map(one).collect()
    }

    fn state(&self) -> PatchingState {
        let version = self.policy.as_ref().map_or(0, |p| p.0);
        PatchingState {
            available: true,
            policy_version: version,
            automation: version > 0,
            assessed_at: 1_790_000_000,
            missing: self
                .missing
                .iter()
                .map(|u| MissingUpdate {
                    id: guid(*u),
                    since: self.missing_since,
                })
                .collect(),
            progress: self.begun.as_ref().map(|b| UpdateProgress {
                kind: update_progress::Kind::Installing.into(),
                title: format!("Simulated update {}", b.update),
                done: self.installs_begun,
                total: self.installs_begun + self.todo.len() as u32,
            }),
            ..PatchingState::default()
        }
    }

    fn run_state(&mut self, run: &str, kind: Kind) {
        self.orders.insert(run.to_owned(), kind);
        self.runs.push(record::Body::RunState(RunState {
            run_id: run.to_owned(),
            kind: kind.into(),
            at_ms: now_ms(),
            ..RunState::default()
        }));
    }

    /// Those the policy installs that are still needed.
    fn deployed(&self) -> Vec<u32> {
        let Some((_, settings, excluded)) = &self.policy else {
            return Vec::new();
        };
        self.has
            .iter()
            .filter(|(u, s)| {
                **s == State::Needed
                    && settings.mode(classification(**u).0) == Mode::Deploy
                    && details(**u, UpdateClassification::Updates).kb > 0
                    && !excluded.contains(&details(**u, UpdateClassification::Updates).kb)
            })
            .map(|(u, _)| *u)
            .collect()
    }

    fn take_policy(&mut self, fleet: &Fleet, sent: &wire::UpdatePolicy) -> Result<(), sim::Error> {
        let content = self.device.verify_updates(sent)?;
        let Ok(settings) = serde_json::from_str::<Settings>(&content.settings) else {
            // None applies yet.
            return Ok(());
        };
        let excluded = content.excluded.into_iter().collect();
        if self.policy.is_none() {
            fleet.applied.fetch_add(1, Ordering::Relaxed);
        }
        let now = Timestamp::now();
        let open = settings.install.next(now, &TimeZone::UTC);
        let open = open.is_some_and(|s| s.contains(now));
        self.policy = Some((sent.version, settings, excluded));
        if open && !self.opened {
            self.opened = true;
            fleet.opened.fetch_add(1, Ordering::Relaxed);
            let all = self.deployed();
            self.todo.extend(all.into_iter().map(|u| (u, None)));
        }
        Ok(())
    }

    fn take_job(&mut self, fleet: &Fleet, job: &Received) {
        lock(&fleet.asked)
            .entry(self.n)
            .or_insert_with(Instant::now);
        let run = &job.run_id;
        if let Some(kind) = self.orders.get(run).copied() {
            // It has it already, and says so.
            return self.run_state(run, kind);
        }
        self.run_state(run, Kind::Held);
        self.run_state(run, Kind::Started);
        let all = match job.content.kind() {
            job_content::Kind::InstallAll => self.deployed(),
            _ => {
                let updates = job.content.updates.iter();
                updates.filter_map(|u| number(&u.id)).collect()
            }
        };
        if all.is_empty() {
            self.run_state(run, Kind::Succeeded);
        }
        for u in all.into_iter().rev() {
            self.todo.push_front((u, Some(run.clone())));
        }
    }

    /// Ends the install under way, as it had to come.
    fn finish(&mut self, fleet: &Fleet) {
        let Some(b) = self.begun.take() else { return };
        let succeeded = !fails(self.n, b.update);
        let mut of = details(b.update, classification(b.update).1);
        of.needs_restart = needs_restart(b.update);
        self.installs
            .push(record::Body::UpdateInstall(UpdateInstall {
                id: b.id.clone(),
                run_id: b.run.clone().unwrap_or_default(),
                details: Some(of),
                started_at_ms: b.at_ms,
                finished_at_ms: now_ms().max(b.at_ms),
                result: if succeeded {
                    update_install::Result::Succeeded
                } else {
                    update_install::Result::Failed
                }
                .into(),
                error_code: if succeeded { 0 } else { BROKE },
                error: if succeeded { "" } else { "It broke." }.into(),
                restart_needed: succeeded && needs_restart(b.update),
            }));
        if succeeded {
            let state = if needs_restart(b.update) {
                State::RestartNeeded
            } else {
                State::Installed
            };
            self.has.insert(b.update, state);
        }
        if let Some(run) = &b.run {
            if !succeeded {
                self.failed.insert(run.clone());
            }
            if !self.todo.iter().any(|(_, r)| r.as_ref() == Some(run)) {
                let failed = self.failed.contains(run);
                self.run_state(
                    run,
                    if failed {
                        Kind::Failed
                    } else {
                        Kind::Succeeded
                    },
                );
                fleet.ordered.fetch_add(1, Ordering::Relaxed);
            }
        }
        self.done.push(Install {
            id: b.id,
            update: b.update,
            by_hand: b.run.is_some(),
            succeeded,
        });
    }

    /// Does what is due by now.
    fn advance(&mut self, fleet: &Fleet) {
        let now = Instant::now();
        if self.begun.as_ref().is_some_and(|b| b.ends <= now) {
            self.finish(fleet);
        }
        while self.begun.is_none()
            && let Some((update, run)) = self.todo.pop_front()
        {
            if run.is_none() && self.has.get(&update) != Some(&State::Needed) {
                // A person had it installed meanwhile.
                continue;
            }
            self.installs_begun += 1;
            let ends = now + takes(self.n, update);
            self.begun = Some(Begun {
                // As the device's own: no other has it.
                id: format!(
                    "0190a0a0-0000-7000-8000-{:06x}{:06x}",
                    self.n, self.installs_begun
                ),
                update,
                run,
                at_ms: now_ms(),
                ends,
            });
        }
        if self.leaves_at.is_none()
            && let Some(at) = self.leaving.iter().position(|l| l.0 <= self.installs_begun)
            && let Some(b) = &self.begun
        {
            let (_, why) = self.leaving.swap_remove(at);
            let left = b.ends.saturating_duration_since(now);
            let when = now + left * (chance(self.n, 3) % 100) / 100;
            self.leaves_at = Some((when, why));
        }
        if self.opened && self.begun.is_none() && self.missing.is_empty() {
            // The next assessment says what the span has left.
            self.missing = self.deployed().into_iter().collect();
            self.missing_since = now_ms() / 1000;
        }
    }

    /// What is said once at the end.
    fn end(&mut self, fleet: &Fleet) -> bool {
        let over = self.opened
            && !self.is_done
            && self.begun.is_none()
            && self.todo.is_empty()
            && self.installs.waiting.is_empty()
            && self.runs.waiting.is_empty();
        if over {
            self.is_done = true;
            lock(&fleet.done).push(Truth {
                id: self.device.id.clone(),
                has: self.has.clone(),
                missing: self.missing.clone(),
                done: std::mem::take(&mut self.done),
            });
        }
        over
    }

    /// One connection, until it is left; why it is.
    async fn work(&mut self, fleet: &Fleet, opening: &Semaphore) -> Result<Leaves, sim::Error> {
        let mut c = {
            let _slot = opening.acquire().await;
            self.device.connect_ready().await?
        };
        c.send(PolicyApplied {
            version: c.policy.version,
            remote_access: c.policy.remote_access,
        })
        .await?;
        self.said = None;
        (self.runs.under_way, self.installs.under_way) = (false, false);
        self.send_hash(&mut c).await?;
        fleet.connected.fetch_add(1, Ordering::Relaxed);
        let worked = self.stay(&mut c, fleet).await;
        fleet.connected.fetch_sub(1, Ordering::Relaxed);
        worked
    }

    async fn send_hash(&self, c: &mut Connection) -> Result<(), sim::Error> {
        let sha256 = report(&self.list())[0].sha256.clone();
        c.send(UpdateReportHash { sha256 }).await
    }

    async fn stay(&mut self, c: &mut Connection, fleet: &Fleet) -> Result<Leaves, sim::Error> {
        let mut heartbeat = interval(HEARTBEAT_EVERY);
        let mut heard = Instant::now();
        let mut coming: Option<JobContents> = None;
        loop {
            self.advance(fleet);
            let state = self.state();
            if self.said.as_ref() != Some(&state) {
                c.send(state.clone()).await?;
                self.said = Some(state);
            }
            self.runs.send(c).await?;
            self.installs.send(c).await?;
            if self.end(fleet) {
                self.send_hash(c).await?;
            }
            let due = self.begun.as_ref().map(|b| b.ends);
            let leaves = self.leaves_at;
            tokio::select! {
                body = c.next() => {
                    heard = Instant::now();
                    match body? {
                        Body::UpdatePolicy(p) => self.take_policy(fleet, &p)?,
                        Body::UpdateReportWanted(_) => {
                            for part in report(&self.list()) {
                                c.send(part).await?;
                            }
                            // Which are missing may be news to the new rows.
                            self.said = None;
                        }
                        Body::Job(job) => coming = JobContents::new(job),
                        Body::JobPart(part) => {
                            if let Some(all) = &mut coming {
                                all.add(&part);
                            }
                        }
                        Body::Acknowledge(a) => match a.queue() {
                            Queue::Runs => self.runs.acknowledged(a.sequence),
                            Queue::Installs => self.installs.acknowledged(a.sequence),
                            _ => {}
                        },
                        _ => {}
                    }
                    if let Some(all) = coming.take_if(|c| c.whole().is_some()) {
                        let job = self.device.verify(&all)?;
                        self.take_job(fleet, &job);
                    }
                }
                () = sleep_until(due.unwrap_or(heard)), if due.is_some() => {}
                () = sleep_until(leaves.map_or(heard, |l| l.0)), if leaves.is_some() => {
                    self.leaves_at = None;
                    return Ok(leaves.map_or(Leaves::Lost, |l| l.1));
                }
                _ = heartbeat.tick() => c.send(Heartbeat {}).await?,
                () = sleep_until(heard + SILENCE_LIMIT) => {
                    return Err(sim::Error::Other("the server fell silent".into()));
                }
            }
        }
    }

    /// Connects again and again.
    async fn live(mut self, fleet: Arc<Fleet>, opening: Arc<Semaphore>) {
        loop {
            let left = self.work(&fleet, &opening).await;
            let back =
                Instant::now() + Duration::from_millis(1000 + chance(self.n, 4) as u64 % 7000);
            match left {
                Ok(Leaves::Restarts) => {
                    fleet.restarted.fetch_add(1, Ordering::Relaxed);
                    sleep_until(back).await;
                    // It does not begin again, but asks the system what became
                    // of it, which has what waited for the restart, too.
                    self.finish(&fleet);
                    for state in self.has.values_mut() {
                        if *state == State::RestartNeeded {
                            *state = State::Installed;
                        }
                    }
                }
                left => {
                    if let Err(e) = left {
                        lock(&fleet.failure).get_or_insert(e.to_string());
                    } else {
                        fleet.lost.fetch_add(1, Ordering::Relaxed);
                    }
                    while Instant::now() < back {
                        self.advance(&fleet);
                        // It is away already.
                        if let Some((_, why)) = self.leaves_at.take() {
                            self.leaving.push((0, why));
                        }
                        sleep(Duration::from_millis(100)).await;
                    }
                }
            }
        }
    }
}

fn guid(u: u32) -> String {
    let update = details(u, UpdateClassification::Updates).update;
    update.map(|r| r.id).unwrap_or_default()
}

fn number(guid: &str) -> Option<u32> {
    u32::from_str_radix(guid.rsplit_once('-')?.1, 16).ok()
}

/// The number of an update as a page shows it.
fn shown(row: &Value) -> Option<u32> {
    let title = row["title"].as_str()?;
    title.strip_prefix("Simulated update ")?.parse().ok()
}

fn matching(admin: &Admin, path: &str) -> Outcome<u64> {
    admin.get(path)?["matching"]
        .as_u64()
        .ok_or_else(|| "no matching".into())
}

/// Does it for each, several at a time; what went wrong.
fn each<T: Sync>(all: &[T], act: impl Fn(&T) -> Outcome<()> + Sync) -> Vec<String> {
    let next = AtomicUsize::new(0);
    let wrong = Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..READERS {
            s.spawn(|| {
                while let Some(one) = all.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if let Err(e) = act(one) {
                        lock(&wrong).push(e.to_string());
                    }
                }
            });
        }
    });
    wrong.into_inner().unwrap_or_default()
}

fn right(what: &str, count: impl fmt::Display, wrong: &[String]) -> bool {
    let met = check(
        what,
        wrong.is_empty(),
        &format!("{count}, {} wrong", wrong.len()),
    );
    for w in wrong.iter().take(3) {
        println!("     such as: {w}");
    }
    met
}

/// Opens the pages about updates as people do, one after the other.
fn pages(admin: &Admin, when: &str, site: &str) -> Outcome<bool> {
    let mut slowest = (Duration::ZERO, String::new());
    let paths = [
        "/rmm/updates?status=pending,missing&sort=since&order=desc".to_owned(),
        "/rmm/updates".to_owned(),
        "/rmm/updates?sort=title&order=asc".to_owned(),
        "/rmm/updates?status=pending,missing&sort=device&order=asc&offset=5000".to_owned(),
        "/rmm/updates?q=KB5001234".to_owned(),
        "/rmm/updates?q=update%20777".to_owned(),
        "/rmm/updates?q=sim-00042&status=pending,missing".to_owned(),
        "/rmm/updates?classification=security_updates&severity=Critical&status=missing".to_owned(),
        format!("/rmm/updates?site_id={site}&device_type=server&status=pending,missing"),
        "/rmm/updates/grouped?status=pending,missing".to_owned(),
        "/rmm/updates/grouped?q=KB5001234".to_owned(),
        "/rmm/updates/grouped".to_owned(),
        "/rmm/update-history".to_owned(),
        "/rmm/update-history?result=failed&installed_by=policy".to_owned(),
        "/rmm/devices?sort=compliance&order=asc".to_owned(),
    ];
    for path in &paths {
        // The first may have to read from the disk.
        let mut best = Duration::MAX;
        for _ in 0..3 {
            let began = Instant::now();
            admin.get(path)?;
            best = best.min(began.elapsed());
        }
        if best > ANSWERS_WITHIN / 2 {
            println!("     {best:.0?} for {path}");
        }
        if best > slowest.0 {
            slowest = (best, path.clone());
        }
    }
    Ok(check(
        &format!("the pages answer within 500 ms {when}"),
        slowest.0 <= ANSWERS_WITHIN,
        &format!("{:.0?} at most, for {}", slowest.0, slowest.1),
    ))
}

/// Compares what the server has with what the devices did.
fn compare(admin: &Admin, settings: &Settings, all: &[Truth]) -> Outcome<bool> {
    let installs: usize = all.iter().map(|t| t.done.len()).sum();
    let mut met = true;

    // Every install, once.
    let stored = matching(admin, "/rmm/update-history?limit=1")?;
    let wrong = each(all, |t| {
        let page = admin.get(&format!("/rmm/update-history?device_id={}&limit=200", t.id))?;
        let rows = page["items"].as_array().ok_or("no items")?;
        let mut rows: HashMap<&str, &Value> = rows
            .iter()
            .filter_map(|r| Some((r["id"].as_str()?, r)))
            .collect();
        if page["matching"] != t.done.len() {
            let have = &page["matching"];
            return Err(format!("{}: {have} installs, not {}", t.id, t.done.len()).into());
        }
        for i in &t.done {
            let row = rows.remove(&*i.id).ok_or_else(|| format!("no {}", i.id))?;
            let by = if i.by_hand { "manual" } else { "policy" };
            let result = if i.succeeded { "succeeded" } else { "failed" };
            let same = shown(row) == Some(i.update)
                && row["installed_by"] == by
                && row["installer"].is_null() != i.by_hand
                && row["result"] == result
                && row["error_code"].as_i64() == (!i.succeeded).then_some(BROKE.into())
                && row["restart_needed"] == (i.succeeded && needs_restart(i.update));
            if !same {
                return Err(format!("{}: {row}", i.id).into());
            }
        }
        Ok(())
    });
    met &= right(
        "every install is recorded once, as it was",
        installs,
        &wrong,
    );
    met &= check(
        "and there are no others",
        stored == installs as u64,
        &format!("{stored} stored, {installs} done"),
    );

    // The totals of each device and of each update, and the rows themselves.
    let mut by_status: HashMap<Status, u64> = HashMap::new();
    let mut by_update: HashMap<u32, HashMap<Status, u64>> = HashMap::new();
    for t in all {
        for (u, status) in t.statuses(settings) {
            *by_status.entry(status).or_default() += 1;
            *by_update.entry(u).or_default().entry(status).or_default() += 1;
        }
    }
    let mut wrong = Vec::new();
    for status in Status::ALL {
        let path = format!("/rmm/updates?status={}&limit=1", status.as_str());
        let (have, want) = (matching(admin, &path)?, by_status.get(status));
        let want = want.copied().unwrap_or(0);
        if have != want {
            wrong.push(format!("{have} are {}, not {want}", status.as_str()));
        }
    }
    met &= right("the counts on Updates are right", by_status.len(), &wrong);
    let wrong = each(all, |t| {
        let device = admin.get(&format!("/rmm/devices/{}", t.id))?;
        let statuses = t.statuses(settings);
        for status in [Status::Installed, Status::Pending, Status::Missing] {
            let want = statuses.values().filter(|s| **s == status).count();
            let have = &device["patching"][status.as_str()];
            if *have != want {
                return Err(format!("{}: {have} {}, not {want}", t.id, status.as_str()).into());
            }
        }
        Ok(())
    });
    met &= right("so are those of every device", all.len(), &wrong);
    let count = matching(admin, "/rmm/updates/grouped?limit=1")?;
    let offsets: Vec<u64> = (0..count).step_by(200).collect();
    let seen = AtomicUsize::new(0);
    let mut wrong = each(&offsets, |offset| {
        let page = admin.get(&format!("/rmm/updates/grouped?limit=200&offset={offset}"))?;
        for row in page["items"].as_array().ok_or("no items")? {
            let u = shown(row).ok_or("an unknown update")?;
            seen.fetch_add(1, Ordering::Relaxed);
            for status in Status::ALL {
                let want = by_update.get(&u).and_then(|b| b.get(status)).copied();
                let have = &row["devices"][status.as_str()];
                if *have != want.unwrap_or(0) {
                    return Err(
                        format!("update {u}: {have} {}, not {want:?}", status.as_str()).into(),
                    );
                }
            }
        }
        Ok(())
    });
    let seen = seen.into_inner();
    if seen != by_update.len() {
        wrong.push(format!("{seen} updates, not {}", by_update.len()));
    }
    met &= right("and of every update", seen, &wrong);
    let some: Vec<&Truth> = all.iter().step_by(20).collect();
    let wrong = each(&some, |t| {
        let mut statuses = t.statuses(settings);
        for offset in [0, 200, 400] {
            let id = &t.id;
            let page = admin.get(&format!(
                "/rmm/updates?device_id={id}&limit=200&offset={offset}&sort=kb&order=asc"
            ))?;
            for row in page["items"].as_array().ok_or("no items")? {
                let u = shown(row).ok_or("an unknown update")?;
                let status = statuses.remove(&u).ok_or("one too many")?;
                let by = t.done.iter().rfind(|i| i.update == u && i.succeeded);
                let by = by.map(|i| if i.by_hand { "manual" } else { "policy" });
                if row["status"] != status.as_str() || row["installed_by"].as_str() != by {
                    return Err(format!("{id}: not {} by {by:?}: {row}", status.as_str()).into());
                }
            }
        }
        if statuses.is_empty() {
            Ok(())
        } else {
            Err(format!("{}: {} rows are not there", t.id, statuses.len()).into())
        }
    });
    met &= right("every row says so, on one device of 20", some.len(), &wrong);
    Ok(met)
}

/// Waits until so many are counted. How long it took, if they were in time.
async fn reached(counter: impl Fn() -> usize, count: usize, limit: Duration) -> Option<Duration> {
    let began = Instant::now();
    while counter() < count {
        if began.elapsed() > limit {
            return None;
        }
        sleep(Duration::from_millis(50)).await;
    }
    Some(began.elapsed())
}

fn time(took: Option<Duration>) -> String {
    took.map_or("not in time".to_owned(), |t| format!("in {t:.1?}"))
}

/// The policies, for desktops and for servers.
struct Policies(Vec<(&'static str, String)>);

impl Policies {
    const KINDS: [&'static str; 2] = ["desktop_updates", "server_updates"];

    fn body(kind: &str, open: bool) -> Value {
        json!({ "name": format!("Load test {kind}"), "description": "", "kind": kind,
                "updates": settings(open) })
    }

    /// Makes them, and has them apply to the site.
    fn make(admin: &Admin, site: &str) -> Outcome<Self> {
        let mut made = Vec::new();
        for kind in Self::KINDS {
            let policy = admin.send("POST", "/rmm/policies", &Self::body(kind, false))?;
            made.push((kind, policy["id"].as_str().ok_or("no id")?.to_owned()));
        }
        let package = json!({ "name": "Load test", "description": "", "endpoint_policy_id": null,
                              "desktop_policy_id": made[0].1, "server_policy_id": made[1].1 });
        let package = admin.send("POST", "/rmm/packages", &package)?;
        let sites = json!({ "site_ids": [site], "package_id": package["id"] });
        admin.send("PUT", "/rmm/site-packages", &sites)?;
        let kbs = (0..UPDATES).step_by(EXCLUDED as usize);
        let kbs = kbs.map(|u| details(u, UpdateClassification::Updates).kb.to_string());
        let exclusion = json!({ "name": "Load test", "note": "", "everywhere": true,
                                "kbs": kbs.collect::<Vec<_>>(), "assignments": [] });
        admin.send("POST", "/rmm/exclusions", &exclusion)?;
        Ok(Self(made))
    }

    fn open(&self, admin: &Admin) -> Outcome<()> {
        for (kind, id) in &self.0 {
            let body = Self::body(kind, true);
            admin.send("PUT", &format!("/rmm/policies/{id}"), &body)?;
        }
        Ok(())
    }
}

/// Has a person install two updates on each of these, all with one click.
fn install_by_hand(admin: &Admin, devices: &[String]) -> Outcome<Vec<String>> {
    let chosen = Mutex::new(Vec::new());
    let wrong = each(devices, |id| {
        let path = format!("/rmm/updates?device_id={id}&status=pending,not_deployed&limit=2");
        let page = admin.get(&path)?;
        for row in page["items"].as_array().ok_or("no items")? {
            lock(&chosen).push(json!({ "device_id": id, "update_id": row["id"] }));
        }
        Ok(())
    });
    let chosen = chosen.into_inner().unwrap_or_default();
    admin.send(
        "POST",
        "/rmm/updates/install",
        &json!({ "updates": chosen }),
    )?;
    Ok(wrong)
}

pub async fn run(server: &str, email: &str, password: &str, count: u32) -> Outcome<bool> {
    let sign_in = {
        let (server, email, password) = (server.to_owned(), email.to_owned(), password.to_owned());
        move || Admin::sign_in(&server, &email, &password)
    };
    let (admin, token, site, policies) = spawn_blocking(move || -> Outcome<_> {
        let admin = sign_in()?;
        let (token, site) = admin.place()?;
        let policies = Policies::make(&admin, &site)?;
        Ok((admin, token, site, policies))
    })
    .await??;

    let mut met = true;
    let agents = enroll(server, &token, count, Machine::windows).await?;
    let devices: Vec<String> = agents.iter().map(|a| a.device.id.clone()).collect();
    let everyone = devices.len();
    let last = agents.last().ok_or("no devices")?.kept.n;
    let fleet = Arc::new(Fleet::default());
    // They return together, but not all at the same moment.
    let opening = Arc::new(Semaphore::new(200));
    let began = Instant::now();
    for agent in agents {
        let pc = Pc::new(agent.kept.n, agent.device);
        tokio::spawn(pc.live(fleet.clone(), opening.clone()));
    }
    let connected = || fleet.connected.load(Ordering::Relaxed);
    let took = reached(connected, everyone, ALL_CONNECTED).await;
    met &= check(
        "all connected within 60 s",
        took.is_some() && lock(&fleet.failure).is_none(),
        &time(took),
    );
    let applied = || fleet.applied.load(Ordering::Relaxed);
    let took = reached(applied, everyone, ALL_CONNECTED).await;
    met &= check("all go by their policy", took.is_some(), &time(took));

    // Their lists: all at once, which daily assessments never are.
    let listed: u64 = (0..count)
        .flat_map(updates_of)
        .filter(|u| classification(*u).0 != Classification::Tools)
        .count() as u64;
    let stored = loop {
        let admin = admin.clone();
        let have = spawn_blocking(move || matching(&admin, "/rmm/updates?limit=1")).await??;
        if have == listed || began.elapsed() > STORED_WITHIN {
            break have;
        }
        sleep(Duration::from_millis(500)).await;
    };
    met &= check(
        "every list is stored",
        stored == listed,
        &format!("{stored} of {listed} rows in {:.1?}", began.elapsed()),
    );
    // The database was empty a minute ago. Until PostgreSQL has looked at what
    // was put into it, it guesses how to answer, now and then badly.
    sleep(STATISTICS_WITHIN).await;
    {
        let (admin, site) = (admin.clone(), site.clone());
        met &= spawn_blocking(move || pages(&admin, "before", &site)).await??;
    }

    // By hand: everything on one device, and two on each of many.
    let clicked = {
        let (admin, one) = (admin.clone(), devices[everyone - 1].clone());
        lock(&fleet.asked).clear();
        spawn_blocking(move || -> Outcome<_> {
            let clicked = Instant::now();
            let job = json!({ "action": "install_all", "device_ids": [one] });
            admin.send("POST", "/rmm/patching/jobs", &job)?;
            Ok(clicked)
        })
        .await??
    };
    let asked = || lock(&fleet.asked).len();
    reached(asked, 1, Duration::from_secs(10)).await;
    let took = lock(&fleet.asked).get(&last).copied();
    let took = took.map(|at| at.saturating_duration_since(clicked));
    met &= check(
        "Install Updates Now begins within 1 s of the click",
        took.is_some_and(|t| t <= STARTS_WITHIN),
        &time(took),
    );
    let some = devices[..BY_HAND.min(everyone - 1)].to_vec();
    let orders = some.len();
    let wrong = {
        let admin = admin.clone();
        spawn_blocking(move || install_by_hand(&admin, &some)).await??
    };
    let ordered = || fleet.ordered.load(Ordering::Relaxed);
    let took = reached(ordered, orders, HAND_WITHIN).await;
    met &= check(
        "what people chose is installed",
        took.is_some() && wrong.is_empty(),
        &format!("on {} devices {}", ordered(), time(took)),
    );

    // The policy's span opens for all.
    let policies = {
        let admin = admin.clone();
        spawn_blocking(move || policies.open(&admin).map(|()| policies)).await??
    };
    drop(policies);
    let opened = || fleet.opened.load(Ordering::Relaxed);
    let took = reached(opened, everyone, ALL_CONNECTED).await;
    met &= check(
        "every device hears that the span is open",
        took.is_some(),
        &time(took),
    );
    let done = || lock(&fleet.done).len();
    let took = reached(done, everyone, SPAN_WITHIN).await;
    met &= check(
        "every device installs what it needs and has told all of it",
        took.is_some() && lock(&fleet.failure).is_none(),
        &format!(
            "{} {}, {} lost their connection and {} restarted meanwhile",
            done(),
            time(took),
            fleet.lost.load(Ordering::Relaxed),
            fleet.restarted.load(Ordering::Relaxed),
        ),
    );
    if let Some(e) = lock(&fleet.failure).as_ref() {
        println!("     the first failure: {e}");
    }

    // The last lists are stored a moment after they were sent.
    let all = std::mem::take(&mut *lock(&fleet.done));
    let settings = settings(true);
    let missing: usize = all
        .iter()
        .flat_map(|t| t.statuses(&settings).into_values())
        .filter(|s| *s == Status::Missing)
        .count();
    let limit = Instant::now() + SETTLED_WITHIN;
    loop {
        let admin = admin.clone();
        let path = "/rmm/updates?status=missing&limit=1";
        let have = spawn_blocking(move || matching(&admin, path)).await??;
        if have == missing as u64 || Instant::now() > limit {
            break;
        }
        sleep(Duration::from_millis(500)).await;
    }
    sleep(Duration::from_secs(2)).await;
    met &= spawn_blocking(move || -> Outcome<_> {
        let same = compare(&admin, &settings, &all)?;
        Ok(pages(&admin, "afterwards", &site)? && same)
    })
    .await??;
    Ok(met)
}
