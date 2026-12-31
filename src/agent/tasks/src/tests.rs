// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Real scripts in the shells of the system this runs on.

#![allow(clippy::unwrap_used)]

use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicI64, Ordering},
};

use link::{Outbox, Queues};
use serde_json::{Value, json};
use signing::Key;
use tokio::sync::{mpsc, watch};
use updates::fake::Fake;
use wire::{CancelRun, Policy, ServerMessage, Variable, agent_message};

use super::*;

/// When the system started, for all tests: only one of them restarts.
static STARTED: AtomicI64 = AtomicI64::new(0);

const DEVICE: &str = "0190a0a0-0000-7000-8000-000000000000";
const LIMIT: Duration = Duration::from_secs(30);

fn run_id(n: u32) -> String {
    format!("0190a0a0-0000-7000-8000-{n:012x}")
}

struct Bed {
    dir: tempfile::TempDir,
    server: Key,
    policy: watch::Sender<Option<Policy>>,
    outbox: Outbox,
    queues: Queues,
    fake: Arc<Fake>,
    messages: mpsc::UnboundedSender<Body>,
    work: JoinHandle<()>,
}

impl Bed {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let server = Key::generate().unwrap();
        Identity {
            server_url: "https://outpost.example.com".into(),
            device_id: DEVICE.into(),
            key: Key::generate().unwrap(),
            command_key: Some(server.public()),
        }
        .save(&dir.path().join("device.toml"))
        .unwrap();
        let policy = watch::Sender::new(Some(Policy {
            scripts: true,
            ..Policy::default()
        }));
        let queues = Queues::open(dir.path());
        let outbox = Outbox::default();
        let fake = Arc::new(Fake::new([]));
        let (messages, work) = Self::start(&dir, &policy, &outbox, &queues, &fake);
        Self {
            dir,
            server,
            policy,
            outbox,
            queues,
            fake,
            messages,
            work,
        }
    }

    fn start(
        dir: &tempfile::TempDir,
        policy: &watch::Sender<Option<Policy>>,
        outbox: &Outbox,
        queues: &Queues,
        fake: &Arc<Fake>,
    ) -> (mpsc::UnboundedSender<Body>, JoinHandle<()>) {
        let (messages, heard) = mpsc::unbounded_channel();
        let system = System {
            updater: Some(fake.clone()),
            started: Arc::new(|| STARTED.load(Ordering::Relaxed)),
            signed_in: Arc::new(|| false),
        };
        let with = Commands {
            outbox: outbox.clone(),
            queues: queues.clone(),
            state: dir.path().to_owned(),
            identity: dir.path().join("device.toml"),
            version: "1.0.0".into(),
            policy: policy.subscribe(),
            revoked: watch::Sender::new(false).subscribe(),
            connected: watch::Sender::new(true).subscribe(),
            messages: heard,
            patched: watch::Sender::new(None),
            busy: watch::Sender::new(false),
        };
        let work = tokio::spawn(tasks_on(with, system));
        (messages, work)
    }

    /// Ends the agent as a crash would, and starts it again.
    async fn restart(&mut self) {
        self.work.abort();
        let _ = (&mut self.work).await;
        (self.messages, self.work) = Self::start(
            &self.dir,
            &self.policy,
            &self.outbox,
            &self.queues,
            &self.fake,
        );
    }

    fn job(&self, n: u32, content: &JobContent, change: impl FnOnce(&mut Job, &mut String)) {
        let content = content.encode_to_vec();
        let mut job = Job {
            run_id: run_id(n),
            expires_at: link::clock_ms() / 1000 + 60,
            ..Job::default()
        };
        let mut device = DEVICE.to_owned();
        change(&mut job, &mut device);
        if job.signature.is_empty() {
            job.signature = Command {
                purpose: Purpose::Job,
                device_id: &device,
                id: &job.run_id,
                expires_at: job.expires_at,
                content: &content,
            }
            .sign(&self.server)
            .to_vec();
        }
        for message in Job::split(&job.run_id, job.expires_at, job.signature, &content) {
            self.say(message);
        }
    }

    fn say(&self, message: impl Into<ServerMessage>) {
        self.messages.send(message.into().body.unwrap()).unwrap();
    }

    fn send(&self, n: u32, content: &JobContent) {
        self.job(n, content, |_, _| {});
    }

    /// Everything said of runs so far, by run.
    fn said(&self) -> BTreeMap<String, Said> {
        let mut all: BTreeMap<String, Said> = BTreeMap::new();
        for body in self.queues.bodies() {
            match body {
                record::Body::RunState(s) => {
                    all.entry(s.run_id.clone()).or_default().states.push(s);
                }
                record::Body::RunOutput(o) => {
                    let said = all.entry(o.run_id).or_default();
                    assert_eq!(said.output.len() as u64, o.position);
                    said.output.push_str(&o.text);
                }
                _ => {}
            }
        }
        all
    }

    async fn until(&self, n: u32, ok: impl Fn(&Said) -> bool) -> Said {
        let began = Instant::now();
        loop {
            let said = self.said().remove(&run_id(n)).unwrap_or_default();
            if ok(&said) {
                return said;
            }
            assert!(began.elapsed() < LIMIT, "{said:?}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn end(&self, n: u32) -> (RunState, String) {
        let said = self
            .until(n, |s| {
                s.states
                    .last()
                    .is_some_and(|s| !matches!(s.kind(), Kind::Held | Kind::Started))
            })
            .await;
        (said.states.last().unwrap().clone(), said.output)
    }

    async fn run(&self, n: u32, content: &JobContent) -> (RunState, String) {
        self.send(n, content);
        self.end(n).await
    }
}

#[derive(Debug, Default)]
struct Said {
    states: Vec<RunState>,
    output: String,
}

impl Said {
    fn kinds(&self) -> Vec<Kind> {
        self.states.iter().map(RunState::kind).collect()
    }
}

fn content(kind: job_content::Kind, task: &str) -> JobContent {
    JobContent {
        kind: kind.into(),
        task: task.into(),
        timeout_seconds: 60,
        ..JobContent::default()
    }
}

/// A script in this system's own shell.
fn native(windows: &str, unix: &str) -> JobContent {
    if cfg!(windows) {
        content(job_content::Kind::Batch, windows)
    } else {
        content(job_content::Kind::Bash, unix)
    }
}

/// Writes to the file named by OUTPOST_TICKS ten times a second, from a
/// process that a process of the script started.
fn ticking(file: &Path) -> JobContent {
    let mut job = native(
        "echo ready\nstart /b cmd /d /q /c \"for /l %%i in (1,1,600) do (echo x>>\"%OUTPOST_TICKS%\"& ping -n 1 -w 100 192.0.2.1>nul)\"\nping -n 60 127.0.0.1>nul\n",
        "echo ready\n(while :; do echo x >> \"$OUTPOST_TICKS\"; sleep 0.1; done) &\nsleep 60\n",
    );
    job.variables.push(Variable {
        name: "ticks".into(),
        value: file.display().to_string(),
        secret: false,
    });
    job
}

async fn is_quiet(file: &Path) -> bool {
    let size = || fs::metadata(file).map_or(0, |m| m.len());
    let before = size();
    assert!(before > 0, "it never ticked");
    tokio::time::sleep(Duration::from_millis(1500)).await;
    size() == before
}

async fn ticks(file: &Path) {
    let began = Instant::now();
    while fs::metadata(file).map_or(0, |m| m.len()) < 5 {
        assert!(began.elapsed() < LIMIT);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn scripts_print_and_exit_with_a_code() {
    let bed = Bed::new();
    let (state, output) = bed
        .run(
            1,
            &native(
                "echo one \u{e9}\necho two>&2\ngoto end\necho never\n:end\nexit /b 3\n",
                "echo one \u{e9}\necho two >&2\nexit 3\n",
            ),
        )
        .await;
    assert_eq!((state.kind(), state.exit_code), (Kind::Failed, Some(3)));
    assert_eq!(output, "one \u{e9}\ntwo\n");
    assert_eq!(state.output_bytes, output.len() as u64);
    let (state, _) = bed.run(2, &native("exit 0", "exit 0")).await;
    assert_eq!((state.kind(), state.exit_code), (Kind::Succeeded, Some(0)));

    let powershell = content(
        job_content::Kind::Powershell,
        "Write-Output \"h\u{e9}llo $($Host.Name.Length -gt 0)\"\nexit 4\n",
    );
    let (state, output) = bed.run(3, &powershell).await;
    if cfg!(windows) {
        assert_eq!((state.kind(), state.exit_code), (Kind::Failed, Some(4)));
        assert_eq!(output, "h\u{e9}llo True\n");
    } else {
        assert_eq!(state.kind(), Kind::Skipped);
        assert_eq!(state.reason, "the task is not for this system");
    }
    // Nothing of them is left.
    let left: Vec<_> = fs::read_dir(bed.dir.path().join("tasks"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(left, ["runs"]);
}

fn row(id: &str, step: Value) -> Value {
    json!({ "id": id, "name": "", "enabled": true, "on_failure": "fail", "step": step })
}

#[tokio::test]
async fn a_script_editor_task_runs_row_by_row_and_hides_its_secret() {
    let bed = Bed::new();
    let (shell, says) = if cfg!(windows) {
        (
            "powershell",
            "\"$env:OUTPOST_USER has $env:OUTPOST_PASSWORD\"\n\"::outpost set found=yes\"",
        )
    } else {
        (
            "bash",
            "echo \"$OUTPOST_USER has $OUTPOST_PASSWORD\"; echo '::outpost set found=yes'",
        )
    };
    let run = |id: &str, shell: &str, script: &str| {
        row(
            id,
            json!({ "kind": "run", "shell": shell, "script": script, "timeout": null,
                    "retries": 0, "save_output_to": null }),
        )
    };
    let other = if cfg!(windows) { "bash" } else { "batch" };
    let holds = json!({ "join": "all", "tests": [
        { "variable": "found", "comparison": "equals", "value": "yes" }] });
    let document = json!({ "format": 1, "parameters": [
            { "name": "user", "label": "", "kind": "text", "default": null, "required": true, "secret": false },
            { "name": "password", "label": "", "kind": "text", "default": null, "required": true, "secret": true },
        ], "rows": [
            run("a", shell, says),
            run("b", other, "exit 1"),
            row("c", json!({ "kind": "if", "condition": holds,
                "then": [row("d", json!({ "kind": "log", "text": "found, @output@" }))],
                "otherwise": [row("e", json!({ "kind": "log", "text": "not found" }))] })),
            row("f", json!({ "kind": "loop", "repeat": { "kind": "times", "times": 2 },
                "rows": [row("g", json!({ "kind": "log", "text": "again" }))] })),
            row("h", json!({ "kind": "end_task", "succeeded": false, "message": "no: @password@" })),
        ] });
    let mut job = content(job_content::Kind::Editor, &document.to_string());
    for (name, value, secret) in [("user", "sam", false), ("password", "hunter2!", true)] {
        job.variables.push(Variable {
            name: name.into(),
            value: value.into(),
            secret,
        });
    }
    let (state, output) = bed.run(1, &job).await;
    assert_eq!(
        output,
        "sam has ***\nfound, sam has ***\nagain\nagain\nno: ***\n"
    );
    assert_eq!((state.kind(), &*state.reason), (Kind::Failed, "no: ***"));
    let rows: Vec<_> = state
        .rows
        .iter()
        .map(|r| (&*r.row_id, r.result(), r.rounds))
        .collect();
    use row_state::Result::{Skipped, Succeeded};
    assert_eq!(
        rows,
        [
            ("a", Succeeded, 1),
            ("b", Skipped, 1),
            ("c", Succeeded, 1),
            ("d", Succeeded, 1),
            ("f", Succeeded, 1),
            ("g", Succeeded, 2),
            ("h", Succeeded, 1),
        ]
    );
    let notes = fs::read_to_string(bed.dir.path().join("tasks/runs")).unwrap();
    assert!(!notes.contains("hunter2"));
}

#[tokio::test]
async fn a_timeout_and_a_cancel_end_everything_a_script_started() {
    let bed = Bed::new();
    let file = bed.dir.path().join("one");
    let mut job = ticking(&file);
    job.timeout_seconds = 3;
    let (state, output) = bed.run(1, &job).await;
    assert_eq!(state.kind(), Kind::TimedOut);
    assert_eq!(state.reason, "it took longer than 3 seconds");
    assert_eq!(output, "ready\n");
    assert!(is_quiet(&file).await);

    let file = bed.dir.path().join("two");
    bed.send(2, &ticking(&file));
    // Waits its turn, and then does not get one.
    bed.send(3, &native("echo never", "echo never"));
    ticks(&file).await;
    bed.say(CancelRun { run_id: run_id(3) });
    let (state, output) = bed.end(3).await;
    assert_eq!((state.kind(), &*output), (Kind::Cancelled, ""));
    bed.say(CancelRun { run_id: run_id(2) });
    let (state, _) = bed.end(2).await;
    assert_eq!(state.kind(), Kind::Cancelled);
    assert!(is_quiet(&file).await);

    // One that is cancelled before it is here is not run when it comes.
    bed.say(CancelRun { run_id: run_id(4) });
    bed.send(4, &native("echo never", "echo never"));
    let said = bed.until(4, |s| s.states.len() == 2).await;
    assert_eq!(said.kinds(), [Kind::Cancelled, Kind::Cancelled]);
}

#[tokio::test]
async fn a_run_starts_once_whatever_happens() {
    let mut bed = Bed::new();
    let file = bed.dir.path().join("count");
    let script = native("echo x>>\"%OUTPOST_FILE%\"", "echo x >> \"$OUTPOST_FILE\"");
    let counting = JobContent {
        variables: vec![Variable {
            name: "file".into(),
            value: file.display().to_string(),
            secret: false,
        }],
        ..script
    };
    for _ in 0..3 {
        bed.send(1, &counting);
    }
    bed.end(1).await;
    bed.send(1, &counting);
    bed.until(1, |s| s.states.len() >= 6).await;

    // The agent dies while one runs and another waits.
    let ticker = bed.dir.path().join("ticks");
    bed.send(2, &ticking(&ticker));
    let mut second = counting.clone();
    second.variables[0].value = bed.dir.path().join("second").display().to_string();
    bed.send(3, &second);
    ticks(&ticker).await;
    bed.restart().await;
    let (state, _) = bed.end(2).await;
    assert_eq!(
        (state.kind(), &*state.reason),
        (Kind::Failed, "interrupted")
    );
    assert!(is_quiet(&ticker).await);
    let (state, _) = bed.end(3).await;
    assert_eq!(state.kind(), Kind::Succeeded);
    // The server did not hear, and sends it again.
    bed.send(2, &ticking(&ticker));
    bed.send(1, &counting);
    bed.until(1, |s| s.states.len() >= 7).await;
    assert!(is_quiet(&ticker).await);
    for file in [file, bed.dir.path().join("second")] {
        let lines = fs::read_to_string(file).unwrap().lines().count();
        assert_eq!(lines, 1);
    }
}

#[tokio::test]
async fn what_is_not_signed_for_this_device_now_is_refused() {
    let bed = Bed::new();
    let job = native("echo never", "echo never");
    bed.job(1, &job, |j, _| j.signature = vec![7; 64]);
    bed.job(2, &job, |j, _| j.expires_at = link::clock_ms() / 1000 - 1);
    bed.job(3, &job, |_, device| *device = run_id(99));
    bed.job(4, &job, |j, _| j.run_id = "../../etc".into());
    // Signed, and then changed.
    let mut changed = false;
    for message in Job::split(&run_id(5), i64::MAX, vec![1; 64], &job.encode_to_vec()) {
        bed.say(message);
        changed = true;
    }
    assert!(changed);
    let began = Instant::now();
    let refused = || -> Vec<CommandRefused> {
        let messages = bed.outbox.messages().into_iter();
        messages
            .filter_map(|m| match m.body {
                Some(agent_message::Body::CommandRefused(r)) => Some(r),
                _ => None,
            })
            .collect()
    };
    while refused().len() < 5 {
        assert!(began.elapsed() < LIMIT);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    for r in refused() {
        assert_eq!(r.purpose(), command_refused::Purpose::Job);
        assert!(!r.reason.is_empty());
    }
    assert!(bed.said().is_empty());
}

#[tokio::test]
async fn with_scripts_off_the_agent_itself_says_no() {
    let bed = Bed::new();
    let job = native("echo never", "echo never");
    bed.policy.send_replace(Some(Policy::default()));
    let (state, output) = bed.run(1, &job).await;
    assert_eq!((state.kind(), &*output), (Kind::Skipped, ""));
    assert_eq!(state.reason, "this device's policy has Scripts off");
    bed.policy.send_replace(None);
    assert_eq!(bed.run(2, &job).await.0.kind(), Kind::Skipped);
}

#[tokio::test]
async fn output_is_shown_while_it_is_printed() {
    let bed = Bed::new();
    bed.say(wire::WatchRuns {
        run_ids: vec![run_id(1)],
    });
    bed.send(
        1,
        &native(
            "echo first\nping -n 4 127.0.0.1>nul\necho last",
            "echo first; sleep 3; echo last",
        ),
    );
    let began = Instant::now();
    let live = loop {
        let live: String = bed
            .outbox
            .messages()
            .into_iter()
            .filter_map(|m| match m.body {
                Some(agent_message::Body::LiveOutput(l)) => Some(l.pieces),
                _ => None,
            })
            .flatten()
            .map(|p| p.text)
            .collect();
        if !live.is_empty() {
            break live;
        }
        assert!(began.elapsed() < LIMIT);
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert_eq!(live, "first\n");
    let said = bed.said().remove(&run_id(1)).unwrap();
    assert_eq!(said.kinds(), [Kind::Held, Kind::Started]);
    assert_eq!(bed.end(1).await.1, "first\nlast\n");
}

fn needed(id: &str) -> updates::Found {
    updates::Found {
        update: updates::Update {
            id: updates::UpdateId {
                id: id.into(),
                revision: 1,
            },
            kb: None,
            title: id.into(),
            classification: patching::Classification::Drivers,
            severity: String::new(),
            released: None,
            size: 1,
            needs_restart: false,
            support_url: String::new(),
        },
        state: patching::State::Needed,
        downloaded: false,
    }
}

#[tokio::test]
async fn updates_are_installed_as_a_run_and_not_beside_a_task() {
    let bed = Bed::new();
    // It needs no scripts.
    bed.fake.put(needed("a"));
    let file = bed.dir.path().join("ticks");
    bed.send(1, &ticking(&file));
    ticks(&file).await;
    let install = JobContent {
        updates: vec![wire::UpdateRef {
            id: "a".into(),
            revision: 1,
        }],
        ..content(job_content::Kind::Install, "")
    };
    bed.send(2, &install);
    bed.send(3, &content(job_content::Kind::Assess, ""));
    bed.until(3, |s| s.kinds() == [Kind::Held]).await;
    bed.policy.send_replace(Some(Policy::default()));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(bed.fake.installs().is_empty());
    bed.say(CancelRun { run_id: run_id(1) });
    let (state, _) = bed.end(2).await;
    assert_eq!(
        (state.kind(), &*state.reason),
        (Kind::Succeeded, "1 update installed")
    );
    assert_eq!(bed.fake.installs().len(), 1);
    let (state, _) = bed.end(3).await;
    assert_eq!(
        (state.kind(), &*state.reason),
        (Kind::Succeeded, "the device needs 0 updates")
    );
}

#[tokio::test]
async fn a_restart_waits_for_its_time_and_is_known_to_have_happened() {
    let mut bed = Bed::new();
    let restart = |delay_seconds| JobContent {
        delay_seconds,
        ..content(job_content::Kind::Restart, "")
    };
    bed.send(1, &restart(3600));
    bed.send(2, &restart(3600));
    bed.until(2, |s| s.kinds() == [Kind::Held, Kind::Started])
        .await;
    // Other work goes on meanwhile, also after the agent began anew.
    bed.restart().await;
    assert_eq!(
        bed.run(3, &native("exit 0", "exit 0")).await.0.kind(),
        Kind::Succeeded
    );
    bed.say(CancelRun { run_id: run_id(1) });
    assert_eq!(bed.end(1).await.0.kind(), Kind::Cancelled);
    assert_eq!(bed.fake.restarts(), 0);
    bed.send(4, &restart(1));
    let began = Instant::now();
    while bed.fake.restarts() == 0 {
        assert!(began.elapsed() < LIMIT);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // The agent comes back without the device having restarted, and with it.
    bed.restart().await;
    let (state, _) = bed.end(4).await;
    assert_eq!(
        (state.kind(), &*state.reason),
        (Kind::Failed, "the device did not restart")
    );
    STARTED.store(link::clock_ms() / 1000 + 1, Ordering::Relaxed);
    bed.restart().await;
    // The other one is not needed any more.
    assert_eq!(bed.end(2).await.0.kind(), Kind::Succeeded);
    assert_eq!(bed.fake.restarts(), 1);
}
