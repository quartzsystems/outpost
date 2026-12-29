// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Tasks on all devices, and terminals: each run begins once and its result
//! arrives once, whatever becomes of the connections and of the server.

use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use serde_json::{Value, json};
use sim::{Connection, Device, Machine, Received, browser::Browser, now_ms};
use tokio::{
    sync::{Semaphore, watch},
    task::{JoinSet, spawn_blocking},
    time::{Instant, interval, sleep, sleep_until},
};
use wire::{
    HEARTBEAT_EVERY, Heartbeat, JobContents, PolicyApplied, Queue, Record, Records, RunOutput,
    RunState, SILENCE_LIMIT, TerminalData, record, run_state::Kind, server_message::Body,
};

use crate::{ALL_CONNECTED, Outcome, admin::Admin, check, enroll, lock, memory};

/// From the click until the page says Running, for one device.
const RUNNING_WITHIN: Duration = Duration::from_secs(1);
/// From the click until every device has the job.
const REACHED_WITHIN: Duration = Duration::from_secs(5);
/// For all of a job's runs: they take five seconds at most, and a device that
/// left is back within five more.
const FINISHED_WITHIN: Duration = Duration::from_secs(60);
/// What each prints.
const PRINTED: usize = 20 << 10;
const PIECE: usize = 8 << 10;
/// Records in one message.
const MOST: usize = 30;
const TERMINALS: usize = 50;
const TYPED: usize = 1 << 20;
/// By how much more memory the server may use at any time while terminals are
/// busy.
const GROWN: u64 = 48 << 20;

/// When a device loses its connection during a job.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Leaves {
    Never,
    /// With the job in hand, which is then as if it had not arrived.
    Before,
    /// After saying that it holds it.
    Held,
    Running,
    /// After sending the result, without having heard that it arrived.
    Unacknowledged,
}

/// What a run of device `n` prints and exits with.
fn printed(n: u32, run: &str) -> String {
    let line = format!("device {n} run {run} ");
    line.repeat(PRINTED / line.len() + 1)[..PRINTED].to_owned()
}

fn exit_code(n: u32) -> i32 {
    if n.is_multiple_of(5) { 3 } else { 0 }
}

/// What all devices share.
struct Fleet {
    /// Whether some leave during a job.
    unsteady: watch::Receiver<bool>,
    /// When each run was received first, and how often it was begun, by the
    /// run.
    received: Mutex<HashMap<String, Instant>>,
    begun: Mutex<HashMap<String, u32>>,
    connected: AtomicUsize,
    failure: Mutex<Option<String>>,
    /// They return together after a restart, but not all at the same moment.
    opening: Semaphore,
}

/// One device and what it keeps on its disk.
struct Runner {
    n: u32,
    device: Device,
    queue_id: u64,
    sequence: u64,
    waiting: VecDeque<Record>,
    /// Runs it has begun, with their state.
    runs: HashMap<String, Kind>,
    /// The one that runs, and when it is done.
    running: Option<(String, Instant)>,
    left_during: Option<String>,
}

impl Runner {
    fn keep(&mut self, body: record::Body) {
        self.sequence += 1;
        self.waiting.push_back(Record {
            sequence: self.sequence,
            body: Some(body),
        });
    }

    fn state(&mut self, run: &str, kind: Kind) {
        self.runs.insert(run.to_owned(), kind);
        let ended = matches!(kind, Kind::Succeeded | Kind::Failed);
        self.keep(record::Body::RunState(RunState {
            run_id: run.to_owned(),
            kind: kind.into(),
            at_ms: now_ms(),
            exit_code: ended.then(|| exit_code(self.n)),
            output_bytes: if ended { PRINTED as u64 } else { 0 },
            ..RunState::default()
        }));
    }

    fn leaves(&self, fleet: &Fleet) -> Leaves {
        if !*fleet.unsteady.borrow() || self.n >= 500 {
            return Leaves::Never;
        }
        [
            Leaves::Before,
            Leaves::Held,
            Leaves::Running,
            Leaves::Unacknowledged,
        ][self.n as usize % 4]
    }

    /// Whether it leaves now; once for each run.
    fn leaves_at(&mut self, fleet: &Fleet, when: Leaves, run: &str) -> bool {
        let now = self.leaves(fleet) == when && self.left_during.as_deref() != Some(run);
        if now {
            self.left_during = Some(run.to_owned());
        }
        now
    }

    async fn send(&self, c: &mut Connection) -> Result<(), sim::Error> {
        if self.waiting.is_empty() {
            return Ok(());
        }
        c.send(Records {
            queue: Queue::Runs.into(),
            queue_id: self.queue_id,
            records: self.waiting.iter().take(MOST).cloned().collect(),
        })
        .await
    }

    /// Takes a job as a real device does. True if it is to leave now.
    fn take(&mut self, fleet: &Fleet, job: &Received) -> bool {
        let run = &job.run_id;
        lock(&fleet.received)
            .entry(run.clone())
            .or_insert_with(Instant::now);
        if self.leaves_at(fleet, Leaves::Before, run) {
            return true;
        }
        if let Some(kind) = self.runs.get(run).copied() {
            // It has it already, and says so.
            self.state(run, kind);
            return false;
        }
        self.state(run, Kind::Held);
        let time = Duration::from_millis(1000 + u64::from(self.n * 7919 % 4000));
        self.running = Some((run.clone(), Instant::now() + time));
        *lock(&fleet.begun).entry(run.clone()).or_default() += 1;
        if self.leaves_at(fleet, Leaves::Held, run) {
            return true;
        }
        self.state(run, Kind::Started);
        false
    }

    fn finish(&mut self) {
        let Some((run, _)) = self.running.take() else {
            return;
        };
        if self.runs.get(&run) == Some(&Kind::Held) {
            // Begun while it was away.
            self.state(&run, Kind::Started);
        }
        let text = printed(self.n, &run);
        for (i, piece) in text.as_bytes().chunks(PIECE).enumerate() {
            self.keep(record::Body::RunOutput(RunOutput {
                run_id: run.clone(),
                position: (i * PIECE) as u64,
                row_id: String::new(),
                text: String::from_utf8_lossy(piece).into_owned(),
            }));
        }
        let kind = if exit_code(self.n) == 0 {
            Kind::Succeeded
        } else {
            Kind::Failed
        };
        self.state(&run, kind);
    }

    /// One connection, until it is lost or left.
    async fn work(&mut self, fleet: &Arc<Fleet>) -> Result<(), sim::Error> {
        let mut c = {
            let _slot = fleet.opening.acquire().await;
            self.device.connect_ready().await?
        };
        c.send(PolicyApplied {
            version: c.policy.version,
            remote_access: c.policy.remote_access,
        })
        .await?;
        fleet.connected.fetch_add(1, Ordering::Relaxed);
        let worked = self.stay(&mut c, fleet).await;
        fleet.connected.fetch_sub(1, Ordering::Relaxed);
        worked
    }

    async fn stay(&mut self, c: &mut Connection, fleet: &Arc<Fleet>) -> Result<(), sim::Error> {
        let mut heartbeat = interval(HEARTBEAT_EVERY);
        let mut heard = Instant::now();
        let mut coming: Option<JobContents> = None;
        let mut under_way = !self.waiting.is_empty();
        self.send(c).await?;
        loop {
            let done = self.running.as_ref().map(|(_, at)| *at);
            tokio::select! {
                body = c.next() => {
                    heard = Instant::now();
                    match body? {
                        Body::Job(job) => coming = JobContents::new(job),
                        Body::JobPart(part) => {
                            if let Some(all) = &mut coming {
                                all.add(&part);
                            }
                        }
                        Body::Acknowledge(a) if a.queue == i32::from(Queue::Runs) => {
                            while self.waiting.front().is_some_and(|r| r.sequence <= a.sequence) {
                                self.waiting.pop_front();
                            }
                            under_way = false;
                        }
                        Body::OpenTerminal(open) => {
                            let Some(ticket) = open.ticket else { continue };
                            self.device.verify_ticket(&ticket)?;
                            let terminal = self.device.connect_terminal(ticket).await?;
                            tokio::spawn(echo(terminal));
                        }
                        _ => {}
                    }
                    if let Some(all) = coming.take_if(|c| c.whole().is_some()) {
                        let job = self.device.verify(&all)?;
                        let leaves = self.take(fleet, &job);
                        if leaves {
                            // What it says last may or may not arrive.
                            return self.send(c).await;
                        }
                        if self.leaves_at(fleet, Leaves::Running, &job.run_id) {
                            self.send(c).await?;
                            sleep(Duration::from_millis(500)).await;
                            return Ok(());
                        }
                    }
                }
                () = sleep_until(done.unwrap_or(heard)), if done.is_some() => {
                    let run = self.running.as_ref().map(|(r, _)| r.clone()).unwrap_or_default();
                    self.finish();
                    if self.leaves_at(fleet, Leaves::Unacknowledged, &run) {
                        return self.send(c).await;
                    }
                }
                _ = heartbeat.tick() => c.send(Heartbeat {}).await?,
                () = sleep_until(heard + SILENCE_LIMIT) => {
                    return Err(sim::Error::Other("the server fell silent".into()));
                }
            }
            if !under_way && !self.waiting.is_empty() {
                self.send(c).await?;
                under_way = true;
            }
        }
    }

    /// Connects again and again.
    async fn live(mut self, fleet: Arc<Fleet>) {
        loop {
            if let Err(e) = self.work(&fleet).await {
                lock(&fleet.failure).get_or_insert(e.to_string());
            }
            sleep(Duration::from_millis(500 + u64::from(self.n * 6151 % 3000))).await;
        }
    }
}

/// A shell that shows what is typed.
async fn echo(mut terminal: Connection) {
    while let Ok(body) = terminal.next().await {
        match body {
            Body::TerminalData(d) => {
                if terminal.send(TerminalData { data: d.data }).await.is_err() {
                    break;
                }
            }
            Body::TerminalEnd(_) => break,
            _ => {}
        }
    }
    terminal.close().await;
}

/// A job that was started.
struct Job {
    id: String,
    clicked: Instant,
}

fn start(admin: &Admin, task: &str, target: &Value) -> Outcome<Job> {
    let clicked = Instant::now();
    let job = json!({ "task_id": task, "target": target });
    let made = admin.send("POST", "/rmm/jobs", &job)?;
    let id = made["id"].as_str().ok_or("no job id")?.to_owned();
    Ok(Job { id, clicked })
}

/// Waits until a job has finished, and compares every run with what its
/// device did.
fn compare(
    admin: &Admin,
    fleet: &Fleet,
    numbers: &HashMap<String, u32>,
    job: &Job,
    what: &str,
) -> Outcome<bool> {
    let path = format!("/rmm/jobs/{}", job.id);
    let mut stands = admin.get(&path)?;
    while stands["finished_at"].is_null() && job.clicked.elapsed() < FINISHED_WITHIN {
        std::thread::sleep(Duration::from_millis(500));
        stands = admin.get(&path)?;
    }
    let took = job.clicked.elapsed();
    let runs = admin.get(&format!("{path}/runs"))?;
    let runs = runs["items"].as_array().ok_or("no runs")?;
    let wrong = Mutex::new(Vec::new());
    let next = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..16 {
            s.spawn(|| {
                while let Some(run) = runs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if let Err(e) = as_it_was(admin, fleet, numbers, run) {
                        lock(&wrong).push(e.to_string());
                    }
                }
            });
        }
    });
    let wrong = lock(&wrong);
    let met = check(
        what,
        !stands["finished_at"].is_null() && runs.len() == numbers.len() && wrong.is_empty(),
        &format!(
            "{} runs in {took:.1?}, {} not as the device did them",
            runs.len(),
            wrong.len()
        ),
    );
    if let Some(w) = wrong.first() {
        println!("     the first: {w}");
    }
    Ok(met)
}

/// Whether the server has a run as its device did it, once.
fn as_it_was(
    admin: &Admin,
    fleet: &Fleet,
    numbers: &HashMap<String, u32>,
    run: &Value,
) -> Outcome<()> {
    let id = run["id"].as_str().ok_or("no run id")?;
    let device = run["device_id"].as_str().ok_or("no device id")?;
    let n = *numbers.get(device).ok_or("an unknown device")?;
    let code = exit_code(n);
    let status = if code == 0 { "succeeded" } else { "failed" };
    if run["status"] != status || run["exit_code"] != code {
        return Err(format!("device {n}: {} with {}", run["status"], run["exit_code"]).into());
    }
    if run["started_at"].is_null() || run["finished_at"].is_null() {
        return Err(format!("device {n}: no times").into());
    }
    let begun = lock(&fleet.begun).get(id).copied().unwrap_or(0);
    if begun != 1 {
        return Err(format!("device {n}: begun {begun} times").into());
    }
    let output = admin.get(&format!("/rmm/runs/{id}/output"))?;
    let pieces = output["pieces"].as_array().ok_or("no output")?;
    let text: String = pieces.iter().filter_map(|p| p["text"].as_str()).collect();
    if text != printed(n, id) || output["bytes"] != PRINTED {
        return Err(format!("device {n}: another output, of {} bytes", text.len()).into());
    }
    Ok(())
}

/// Has whoever started the server kill it and start it again.
async fn restart(file: &PathBuf) -> Outcome<()> {
    std::fs::write(file, "")?;
    let limit = Instant::now() + Duration::from_secs(30);
    while file.exists() {
        if Instant::now() > limit {
            return Err("the server was not restarted".into());
        }
        sleep(Duration::from_millis(50)).await;
    }
    Ok(())
}

async fn all_connected(fleet: &Fleet, count: usize) -> bool {
    let limit = Instant::now() + ALL_CONNECTED;
    while fleet.connected.load(Ordering::Relaxed) < count {
        if Instant::now() > limit {
            return false;
        }
        sleep(Duration::from_millis(100)).await;
    }
    true
}

/// One browser types 1 MB into a terminal and compares what is shown.
async fn terminal(admin: &Admin, server: &str, device: &str, n: usize) -> Outcome<()> {
    let opened = {
        let (admin, path) = (admin.clone(), format!("/rmm/devices/{device}/terminal"));
        spawn_blocking(move || admin.send("POST", &path, &json!({ "columns": 80, "rows": 24 })))
            .await??
    };
    let address = opened["address"].as_str().ok_or("no address")?;
    let mut browser = Browser::open(server, admin.cookie(), address).await?;
    let typed: Vec<u8> = (0..TYPED).map(|i| ((i * 31 + n) % 251) as u8).collect();
    let (mut at, mut same) = (0, true);
    browser
        .converse(&typed, Duration::from_secs(60), |shown| {
            same &= typed.get(at..at + shown.len()) == Some(shown);
            at += shown.len();
            at >= TYPED
        })
        .await?;
    browser.disconnect().await?;
    if same {
        Ok(())
    } else {
        Err("it shows something else than was typed".into())
    }
}

async fn terminals(admin: &Admin, server: &str, devices: &[String]) -> Outcome<bool> {
    let before = memory();
    let most = Arc::new(Mutex::new(before));
    let watching = {
        let most = most.clone();
        tokio::spawn(async move {
            loop {
                let now = memory();
                {
                    let mut most = lock(&most);
                    *most = (*most).max(now);
                }
                sleep(Duration::from_millis(50)).await;
            }
        })
    };
    let began = Instant::now();
    let mut tasks = JoinSet::new();
    for (n, device) in devices.iter().take(TERMINALS).cloned().enumerate() {
        let (admin, server) = (admin.clone(), server.to_owned());
        tasks.spawn(async move { terminal(&admin, &server, &device, n).await });
    }
    let mut failed = Vec::new();
    while let Some(one) = tasks.join_next().await {
        if let Err(e) = one? {
            failed.push(e.to_string());
        }
    }
    watching.abort();
    let mut met = check(
        "50 terminals show 1 MB each as it was typed",
        failed.is_empty(),
        &format!("{} failed, in {:.1?}", failed.len(), began.elapsed()),
    );
    if let Some(e) = failed.first() {
        println!("     the first failure: {e}");
    }
    let most = *lock(&most);
    if let (Some(before), Some(most)) = (before, most) {
        met &= check(
            "the server's memory stays flat meanwhile",
            most <= before + GROWN,
            &format!("{} MB, {} MB at most", before >> 20, most >> 20),
        );
    } else {
        println!("     the server's memory cannot be told here");
    }
    Ok(met)
}

pub async fn run(server: &str, email: &str, password: &str, count: u32) -> Outcome<bool> {
    let restart_file = std::env::var_os("OUTPOST_RESTART_FILE").map(PathBuf::from);
    let sign_in = {
        let (server, email, password) = (server.to_owned(), email.to_owned(), password.to_owned());
        move || Admin::sign_in(&server, &email, &password)
    };
    let (admin, token, task, seen) = spawn_blocking(move || -> Outcome<_> {
        let admin = sign_in()?;
        let token = admin.token()?;
        let task = json!({
            "name": "Load test", "description": "", "systems": ["linux"], "timeout_seconds": 600,
            "content": { "kind": "bash", "script": "echo" },
        });
        let task = admin.send("POST", "/rmm/tasks", &task)?;
        let task = task["id"].as_str().ok_or("no task id")?.to_owned();
        let seen = admin.watch_runs()?;
        Ok((admin, token, task, seen))
    })
    .await??;

    let mut met = true;
    let agents = enroll(server, &token, count, Machine::number).await?;
    let numbers: HashMap<String, u32> = agents
        .iter()
        .map(|a| (a.device.id.clone(), a.kept.n))
        .collect();
    let devices: Vec<String> = agents.iter().map(|a| a.device.id.clone()).collect();
    let (unsteady, is_unsteady) = watch::channel(false);
    let fleet = Arc::new(Fleet {
        unsteady: is_unsteady,
        received: Mutex::default(),
        begun: Mutex::default(),
        connected: AtomicUsize::new(0),
        failure: Mutex::default(),
        opening: Semaphore::new(200),
    });
    for agent in agents {
        let runner = Runner {
            n: agent.kept.n,
            queue_id: u64::from(agent.kept.n) + 1,
            device: agent.device,
            sequence: 0,
            waiting: VecDeque::new(),
            runs: HashMap::new(),
            running: None,
            left_during: None,
        };
        tokio::spawn(runner.live(fleet.clone()));
    }
    let began = Instant::now();
    let connected = all_connected(&fleet, devices.len()).await;
    met &= check(
        "all connected within 60 s",
        connected && lock(&fleet.failure).is_none(),
        &format!("in {:.1?}", began.elapsed()),
    );

    let on = |target: Value| {
        let (admin, task) = (admin.clone(), task.clone());
        async move { spawn_blocking(move || start(&admin, &task, &target)).await? }
    };
    let all = json!({ "kind": "all" });
    let compared = |job: Job, numbers: HashMap<String, u32>, what: &'static str| {
        let (admin, fleet) = (admin.clone(), fleet.clone());
        async move { spawn_blocking(move || compare(&admin, &fleet, &numbers, &job, what)).await? }
    };

    // One device, to see how long it takes until it runs.
    let one = devices[0].clone();
    let job = on(json!({ "kind": "devices", "device_ids": [one] })).await?;
    let limit = job.clicked + Duration::from_secs(10);
    let running = loop {
        if let Some(at) = lock(&seen).get(&job.id) {
            break Some(at.saturating_duration_since(job.clicked));
        }
        if Instant::now() > limit {
            break None;
        }
        sleep(Duration::from_millis(5)).await;
    };
    met &= check(
        "shown running within 1 s of the click",
        running.is_some_and(|r| r <= RUNNING_WITHIN),
        &running.map_or("never".to_owned(), |r| format!("{r:.1?}")),
    );
    let alone = numbers.iter().filter(|(id, _)| **id == one);
    let alone = alone.map(|(id, n)| (id.clone(), *n)).collect();
    met &= compared(job, alone, "its run is right").await?;

    // Everywhere, undisturbed.
    lock(&fleet.received).clear();
    let job = on(all.clone()).await?;
    let clicked = job.clicked;
    met &= compared(job, numbers.clone(), "every run is right, once").await?;
    {
        let received = lock(&fleet.received);
        let last = received.values().max().copied().unwrap_or(clicked);
        let took = last.saturating_duration_since(clicked);
        met &= check(
            "the job reaches every device within 5 s",
            received.len() == devices.len() && took <= REACHED_WITHIN,
            &format!("{} in {took:.1?}", received.len()),
        );
    }

    // While 500 lose their connection at one moment or another.
    all_connected(&fleet, devices.len()).await;
    unsteady.send_replace(true);
    let job = on(all.clone()).await?;
    let what = "every run is right, once, while 500 devices leave and return";
    met &= compared(job, numbers.clone(), what).await?;
    unsteady.send_replace(false);

    // While the server is killed and starts again.
    if let Some(file) = &restart_file {
        all_connected(&fleet, devices.len()).await;
        let job = on(all).await?;
        sleep(Duration::from_millis(1500)).await;
        restart(file).await?;
        println!("     the server was killed during a job, and started again");
        let what = "every run is right, once, though the server was killed";
        met &= compared(job, numbers.clone(), what).await?;
    }

    met &= all_connected(&fleet, devices.len()).await;
    sleep(Duration::from_secs(2)).await;
    met &= terminals(&admin, server, &devices).await?;
    Ok(met)
}
