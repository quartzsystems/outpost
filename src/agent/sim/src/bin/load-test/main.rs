// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Many simulated devices against one server, to check the targets it is
//! built for. Fails if one is missed.
//!
//! ```text
//! load-test SERVER EMAIL [AGENTS] [SECONDS] [MINUTES]
//! load-test SERVER EMAIL tasks [AGENTS]
//! load-test SERVER EMAIL updates [AGENTS]
//! load-test SERVER EMAIL remote [AGENTS] [SECONDS]
//! ```
//!
//! SERVER is a fresh instance on plain `http://`, EMAIL its administrator, whose
//! password is in `OUTPOST_PASSWORD`. AGENTS (2000) stay for SECONDS (600),
//! each delivering what it measured every minute, while the pages of 50 are
//! open. Then all are away for a little more than MINUTES (5), after which
//! the servers among them have raised an alert, and come back with what they
//! measured meanwhile. On Linux, the file `OUTPOST_PID_FILE` has the server's
//! process id, whose memory is looked at.
//!
//! The second form runs a task on all of them, while they stay, while a
//! quarter of them lose their connection at different moments, and while the
//! server is killed and started again; that is done by whoever started it when
//! the file `OUTPOST_RESTART_FILE` appears, which is removed afterwards. Then
//! 50 terminals show 1 MB each.
//!
//! The third has all of them report 460 updates of 20,000 each, has people
//! install some by hand, and opens the policy's span for the rest, while a
//! quarter lose their connection and a tenth restart in the middle of an
//! install.
//!
//! The fourth holds 50 remote desktop sessions for SECONDS (300) while all of
//! them do their work. 20 of them show two displays; each display has 5 Mbit/s.

mod admin;
mod device;
mod history;
mod remote;
mod tasks;
mod updates;

use std::{
    collections::{HashMap, HashSet},
    error::Error,
    process::ExitCode,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use admin::{Admin, Page, Seen};
use device::{Recorder, Until};
use history::Measured;
use signing::Role;
use sim::{Connection, Device, Machine};
use tokio::{
    sync::{Semaphore, mpsc},
    task::{JoinSet, spawn_blocking},
    time::Instant,
};

type Outcome<T> = Result<T, Box<dyn Error + Send + Sync>>;

const ALL_CONNECTED: Duration = Duration::from_secs(60);
const SHOWN_ONLINE: Duration = Duration::from_secs(2);
const SHOWN_OFFLINE: Duration = Duration::from_secs(30);
const SAMPLE_LATE: Duration = Duration::from_secs(2);
/// After the minutes the check allows, or after passing for long enough.
const ALERT_LATE: Duration = Duration::from_secs(30);
/// How many device pages are open.
const PAGES: usize = 50;
/// How many devices fall silent at the end.
const SILENT: usize = 50;
/// Connections being opened at once. Real agents wait a random time first.
const OPENING: usize = 200;
/// By how much more memory the server may use at the end than at the start,
/// with the same devices connected.
const GROWN: u64 = 64 << 20;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Prints one result; true if the target was met.
fn check(what: &str, met: bool, measured: &str) -> bool {
    println!("{} {what}: {measured}", if met { "ok  " } else { "MISS" });
    met
}

/// The memory the server uses, where that can be told.
fn memory() -> Option<u64> {
    let pid = std::fs::read_to_string(std::env::var("OUTPOST_PID_FILE").ok()?).ok()?;
    let status = std::fs::read_to_string(format!("/proc/{}/status", pid.trim())).ok()?;
    let line = status.lines().find_map(|l| l.strip_prefix("VmRSS:"))?;
    let kb: u64 = line.trim().trim_end_matches("kB").trim().parse().ok()?;
    Some(kb * 1024)
}

/// Devices, each with when something happened to it.
type Times = Vec<(String, Instant)>;

/// The longest from each device's time to what was seen, and how many devices
/// it was not seen of.
fn longest(since: &Times, seen: &HashMap<String, Instant>) -> (Duration, usize) {
    let mut worst = Duration::ZERO;
    let mut missing = 0;
    for (id, from) in since {
        match seen.get(id) {
            Some(at) => worst = worst.max(at.saturating_duration_since(*from)),
            None => missing += 1,
        }
    }
    (worst, missing)
}

/// One device and what it keeps.
struct Agent {
    device: Device,
    kept: Recorder,
}

async fn enroll(
    server: &str,
    token: &str,
    count: u32,
    machine: fn(u32) -> Machine,
) -> Outcome<Vec<Agent>> {
    let slots = Arc::new(Semaphore::new(32));
    let mut tasks = JoinSet::new();
    for n in 0..count {
        let (server, token, slots) = (server.to_owned(), token.to_owned(), slots.clone());
        tasks.spawn(async move {
            let _slot = slots.acquire_owned().await;
            let device = Device::enroll(&server, &token, &machine(n)).await?;
            let kept = Recorder::new(n);
            Ok::<_, sim::Error>(Agent { device, kept })
        });
    }
    let mut agents = Vec::new();
    while let Some(agent) = tasks.join_next().await {
        agents.push(agent??);
    }
    Ok(agents)
}

type Connected = Vec<(Agent, Connection)>;

/// Agents doing their work on open connections.
struct Working {
    tasks: JoinSet<(Agent, Result<Connection, sim::Error>)>,
    /// When each was connected.
    welcomed: Times,
}

/// Connects them all; each works from the moment it is connected.
async fn connect(agents: Vec<Agent>, until: Until, met: &mut bool) -> Working {
    let count = agents.len();
    let slots = Arc::new(Semaphore::new(OPENING));
    let (tell, mut told) = mpsc::unbounded_channel();
    let mut tasks = JoinSet::new();
    let began = Instant::now();
    for mut agent in agents {
        let (slots, tell) = (slots.clone(), tell.clone());
        tasks.spawn(async move {
            let slot = slots.acquire_owned().await;
            let connected = agent.device.connect(Role::Rmm).await;
            drop(slot);
            let worked = match connected {
                Ok(mut c) => {
                    let _ = tell.send(Ok((agent.device.id.clone(), Instant::now())));
                    drop(tell);
                    device::stay(&mut c, &mut agent.kept, until)
                        .await
                        .map(|()| c)
                }
                Err(e) => {
                    let _ = tell.send(Err(e.to_string()));
                    Err(e)
                }
            };
            (agent, worked)
        });
    }
    drop(tell);
    let (mut welcomed, mut refused) = (Vec::new(), Vec::new());
    while let Some(one) = told.recv().await {
        match one {
            Ok(w) => welcomed.push(w),
            Err(e) => refused.push(e),
        }
    }
    let took = began.elapsed();
    *met &= check(
        "all connected within 60 s",
        refused.is_empty() && took <= ALL_CONNECTED,
        &format!("{} of {count} in {took:.1?}", welcomed.len()),
    );
    if let Some(e) = refused.first() {
        println!("     the first failure: {e}");
    }
    Working { tasks, welcomed }
}

impl Working {
    /// Waits until they are done.
    async fn done(mut self, what: &str, met: &mut bool) -> Outcome<Connected> {
        let mut left = Vec::new();
        let mut lost = Vec::new();
        while let Some(done) = self.tasks.join_next().await {
            match done? {
                (agent, Ok(connection)) => left.push((agent, connection)),
                (_, Err(e)) => lost.push(e.to_string()),
            }
        }
        *met &= check(what, lost.is_empty(), &format!("{} lost", lost.len()));
        if let Some(e) = lost.first() {
            println!("     the first failure: {e}");
        }
        Ok(left)
    }
}

/// Checks that devices were shown online, with no gap in the stream since it
/// had begun `resets` times.
fn shown_online(welcomed: &Times, seen: &Seen, resets: u32) -> bool {
    let (worst, missing) = longest(welcomed, &seen.online);
    let gaps = seen.resets.saturating_sub(resets);
    check(
        "shown online within 2 s of the handshake",
        missing == 0 && worst <= SHOWN_ONLINE && gaps == 0,
        &format!("{worst:.1?} at most, {missing} not shown, {gaps} gaps"),
    )
}

/// Checks what the open pages got in `time`, after `before`.
fn shown_live(what: &str, pages: &[Page], before: &[Page], time: Duration) -> bool {
    let late = pages.iter().map(|p| p.late).max().unwrap_or_default();
    let got = pages.iter().zip(before).map(|(p, b)| p.samples - b.samples);
    let fewest = got.min().unwrap_or(0);
    let due = time.as_secs() / wire::SAMPLE_EVERY.as_secs();
    check(
        what,
        late <= SAMPLE_LATE && fewest + 3 >= due,
        &format!(
            "{late:.1?} at most, {fewest} samples or more of {due} on {} pages",
            pages.len()
        ),
    )
}

/// Checks that each of these had one alert event, at most 30 s after `due`,
/// and no other device had one.
fn alerted(
    what: &str,
    servers: &Times,
    seen: &HashMap<String, Vec<Instant>>,
    due: Duration,
) -> bool {
    let mut once = 0;
    let mut worst = Duration::ZERO;
    for (id, since) in servers {
        if let Some([at]) = seen.get(id).map(Vec::as_slice) {
            once += 1;
            worst = worst.max(at.saturating_duration_since(*since + due));
        }
    }
    check(
        what,
        once == servers.len() && seen.len() == once && worst <= ALERT_LATE,
        &format!(
            "{once} of {} once, {} devices in all, {worst:.1?} late at most",
            servers.len(),
            seen.len()
        ),
    )
}

/// Compares the whole history while the agents stay connected.
async fn compare(admin: &Admin, left: Connected, met: &mut bool) -> Outcome<Connected> {
    let undelivered: usize = left.iter().map(|(a, _)| a.kept.waiting()).sum();
    let measured: Vec<_> = left
        .iter()
        .map(|(a, _)| Measured {
            id: a.device.id.clone(),
            n: a.kept.n,
            minutes: a.kept.minutes(),
        })
        .collect();
    let rows: usize = measured.iter().map(Measured::rows).sum();
    let compared = Arc::new(AtomicBool::new(false));
    let mut tasks = JoinSet::new();
    for (mut agent, mut c) in left {
        let compared = compared.clone();
        tasks.spawn(async move {
            while !compared.load(Ordering::Relaxed) {
                let soon = Until::Time(Instant::now() + Duration::from_secs(5));
                device::stay(&mut c, &mut agent.kept, soon).await?;
            }
            Ok::<_, sim::Error>((agent, c))
        });
    }
    let began = Instant::now();
    let admin = admin.clone();
    let wrong = spawn_blocking(move || history::differences(&admin, &measured)).await?;
    compared.store(true, Ordering::Relaxed);
    *met &= check(
        "every row is stored exactly once",
        undelivered == 0 && wrong.is_empty(),
        &format!(
            "{rows} rows, {undelivered} minutes not delivered, {} devices differ (read in {:.1?})",
            wrong.len(),
            began.elapsed()
        ),
    );
    if let Some(w) = wrong.first() {
        println!("     the first difference: {w}");
    }
    let mut left = Vec::new();
    while let Some(one) = tasks.join_next().await {
        left.push(one??);
    }
    Ok(left)
}

/// Some fall silent: they keep their sockets open and say nothing. The others
/// carry on, so the server is as busy as before.
async fn silence(mut left: Connected, seen: &Mutex<Seen>) -> Outcome<bool> {
    let silent = left.split_off(left.len().saturating_sub(SILENT));
    lock(seen).offline.clear();
    let fell_silent: Times = silent
        .iter()
        .map(|(a, _)| (a.device.id.clone(), Instant::now()))
        .collect();
    let until = Instant::now() + SHOWN_OFFLINE + Duration::from_secs(1);
    let mut others = JoinSet::new();
    for (_, mut connection) in left {
        others.spawn(async move { connection.stay(until).await.is_ok() });
    }
    let mut also_lost = 0;
    while let Some(stayed) = others.join_next().await {
        also_lost += usize::from(!stayed?);
    }
    tokio::time::sleep_until(until).await;
    let (worst, missing) = longest(&fell_silent, &lock(seen).offline);
    let met = check(
        "shown offline within 30 s of falling silent",
        missing == 0 && worst <= SHOWN_OFFLINE && also_lost == 0,
        &format!("{worst:.1?} at most, {missing} not shown, {also_lost} others lost"),
    );
    drop(silent);
    Ok(met)
}

async fn run() -> Outcome<bool> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let (server, email) = match &arguments[..] {
        [server, email, ..] => (server.clone(), email.clone()),
        _ => {
            return Err(
                "usage: load-test SERVER EMAIL [AGENTS] [SECONDS] [MINUTES], or tasks, updates or remote [AGENTS]"
                    .into(),
            );
        }
    };
    let password = std::env::var("OUTPOST_PASSWORD")?;
    if arguments.get(2).is_some_and(|a| a == "tasks") {
        let count: u32 = arguments.get(3).map_or(Ok(2000), |s| s.parse())?;
        return tasks::run(&server, &email, &password, count).await;
    }
    if arguments.get(2).is_some_and(|a| a == "updates") {
        let count: u32 = arguments.get(3).map_or(Ok(2000), |s| s.parse())?;
        return updates::run(&server, &email, &password, count).await;
    }
    if arguments.get(2).is_some_and(|a| a == "remote") {
        let count: u32 = arguments.get(3).map_or(Ok(2000), |s| s.parse())?;
        let time = Duration::from_secs(arguments.get(4).map_or(Ok(300), |s| s.parse())?);
        return remote::run(&server, &email, &password, count, time).await;
    }
    let count: u32 = arguments.get(2).map_or(Ok(2000), |s| s.parse())?;
    let stay = Duration::from_secs(arguments.get(3).map_or(Ok(600), |s| s.parse())?);
    let minutes: u64 = arguments.get(4).map_or(Ok(5), |s| s.parse())?;

    let (admin, token, seen) = {
        let server = server.clone();
        spawn_blocking(move || -> Outcome<_> {
            let admin = Admin::sign_in(&server, &email, &password)?;
            admin.offline_after(minutes)?;
            let (token, seen) = (admin.token()?, admin.watch()?);
            Ok((admin, token, seen))
        })
        .await??
    };
    let began = Instant::now();
    let agents = enroll(&server, &token, count, Machine::number).await?;
    println!("     enrolled {count} devices in {:.1?}", began.elapsed());
    let looked_at: Vec<String> = agents
        .iter()
        .take(PAGES)
        .map(|a| a.device.id.clone())
        .collect();
    let mut met = true;

    // Connect them all, look at some, and let them work.
    let until = Until::Time(Instant::now() + stay);
    let working = connect(agents, until, &mut met).await;
    tokio::time::sleep(SHOWN_ONLINE).await;
    met &= shown_online(&working.welcomed, &lock(&seen), 1);
    let pages = {
        let admin = admin.clone();
        spawn_blocking(move || admin.open_pages(&looked_at)).await??
    };
    let opened = Instant::now();
    tokio::time::sleep(Duration::from_secs(60).min(stay / 2)).await;
    let memory_before = memory();
    let what = format!("stayed connected for {} s", stay.as_secs());
    let left = working.done(&what, &mut met).await?;
    let nothing = vec![Page::default(); PAGES];
    let time = opened.elapsed();
    met &= shown_live(
        "live samples arrive within 2 s",
        &lock(&pages),
        &nothing,
        time,
    );

    // All leave at once, for so long that servers raise an alert.
    let mut agents = Vec::new();
    let mut servers = Times::new();
    for (agent, connection) in left {
        // As `Machine::number` makes them.
        if agent.kept.n.is_multiple_of(4) {
            servers.push((agent.device.id.clone(), Instant::now()));
        }
        drop(connection);
        agents.push(agent);
    }
    let limit = Duration::from_secs(minutes * 60);
    println!("     all left, for a little more than {minutes} minutes");
    tokio::time::sleep(limit + ALERT_LATE + Duration::from_secs(5)).await;
    met &= alerted(
        "an alert for each server within 30 s of its time",
        &servers,
        &lock(&seen).opened,
        limit,
    );

    // They return with what they measured, until their alerts have closed.
    let before = lock(&pages).clone();
    let resets = {
        let mut seen = lock(&seen);
        seen.online.clear();
        seen.resets
    };
    let back = Instant::now();
    let until = Until::Time(back + wire::PASS_FOR + ALERT_LATE + Duration::from_secs(30));
    let working = connect(agents, until, &mut met).await;
    let ids: HashSet<String> = servers.into_iter().map(|(id, _)| id).collect();
    let mut servers = working.welcomed.clone();
    servers.retain(|(id, _)| ids.contains(id));
    tokio::time::sleep(SHOWN_ONLINE).await;
    met &= shown_online(&working.welcomed, &lock(&seen), resets);
    let mut left = working.done("stayed after returning", &mut met).await?;
    let time = back.elapsed().saturating_sub(ALL_CONNECTED / 6);
    met &= shown_live(
        "live samples arrive within 2 s behind a backlog",
        &lock(&pages),
        &before,
        time,
    );
    met &= alerted(
        "the alerts close within 30 s of 2 minutes",
        &servers,
        &lock(&seen).closed,
        wire::PASS_FOR,
    );

    // The last minutes, and then nothing more.
    let deadline = Until::Delivered(Instant::now() + Duration::from_secs(60));
    let mut tasks = JoinSet::new();
    for (mut agent, mut c) in left {
        agent.kept.stop();
        tasks.spawn(async move {
            device::stay(&mut c, &mut agent.kept, deadline).await?;
            Ok::<_, sim::Error>((agent, c))
        });
    }
    left = Vec::new();
    while let Some(one) = tasks.join_next().await {
        left.push(one??);
    }
    left = compare(&admin, left, &mut met).await?;
    let (open, closed) = {
        let admin = admin.clone();
        spawn_blocking(move || -> Outcome<_> {
            Ok((admin.alerts("open")?, admin.alerts("closed")?))
        })
        .await??
    };
    met &= check(
        "every alert opened and closed once",
        open == 0 && usize::try_from(closed)? == servers.len(),
        &format!("{open} open, {closed} closed, {} servers", servers.len()),
    );
    if let (Some(before), Some(after)) = (memory_before, memory()) {
        met &= check(
            "the server's memory is back near where it started",
            after <= before + GROWN,
            &format!("{} MB, then {} MB", before >> 20, after >> 20),
        );
    } else {
        println!("     the server's memory cannot be told here");
    }
    Ok(silence(left, &seen).await? && met)
}

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => {
            eprintln!("load-test: a target was missed");
            ExitCode::FAILURE
        }
        Err(e) => {
            eprintln!("load-test: {e}");
            ExitCode::FAILURE
        }
    }
}
