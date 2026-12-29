// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Running tasks on a device: each once, one at a time, and only what the
//! server has signed.
//!
//! What people have it do with its updates arrives the same way, and is
//! handed to the [`patcher`], which runs beside this. A task and an install
//! never run together: whoever has the turn goes on.

mod output;
mod records;
mod script;

use std::{
    collections::{HashSet, VecDeque},
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use agent::{Commands, Monitor};
use link::Identity;
use patcher::{Answer, Order, System, What, With};
use signing::{Command, Purpose};
use task::{
    Document, Exit, Host, Interpreter, Outcome, RowReport, RowResult, Script, Shell, Variables,
};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot, watch},
    task::JoinHandle,
    time::{Instant, MissedTickBehavior, interval, sleep_until},
};
use wire::{
    CommandRefused, Job, JobContent, JobContents, LIVE_OUTPUT_EVERY, Message, RowState, RunState,
    command_refused, job_content, record, row_state, run_state::Kind, server_message::Body,
};

use crate::{
    output::Printer,
    records::{Opened, Records, State, is_id},
    script::{Private, Shells, this_system},
};

/// How often the beginning of the output is kept for the server.
const KEEP_EVERY: u32 = 20;
/// Between tries to open the records.
const AGAIN: Duration = Duration::from_secs(60);
/// A system that was told to restart ends this agent well within this time.
const RESTARTS_WITHIN: Duration = Duration::from_secs(10 * 60);

pub fn tasks(with: Commands) -> Monitor {
    tasks_on(with, System::this())
}

/// The same with another system's updates, for tests and simulated devices.
pub fn tasks_on(with: Commands, system: System) -> Monitor {
    let turn = Arc::new(Semaphore::new(1));
    let (patching, messages) = mpsc::unbounded_channel();
    let patcher_busy = watch::Sender::new(false);
    let started = system.started.clone();
    let patcher = patcher::patcher(With {
        system,
        outbox: with.outbox.clone(),
        queues: with.queues.clone(),
        state: with.state.clone(),
        identity: with.identity.clone(),
        policy: with.policy.clone(),
        revoked: with.revoked.clone(),
        turn: turn.clone(),
        messages,
        patched: with.patched.clone(),
        busy: patcher_busy.clone(),
    });
    let runner = async move {
        let directory = with.state.join("tasks");
        // Without them nothing can run: it might be the second time.
        let Opened {
            records,
            held,
            started: interrupted,
            restarts,
        } = loop {
            match open(&directory) {
                Ok(opened) => break opened,
                Err(e) => tracing::error!(error = %e, "cannot read which tasks ran; none will"),
            }
            tokio::time::sleep(AGAIN).await;
        };
        let mut runner = Runner {
            with,
            directory,
            records,
            coming: None,
            waiting: held.into(),
            current: None,
            watched: HashSet::new(),
            turn,
            patching,
            patcher_busy: patcher_busy.subscribe(),
            restarts: Vec::new(),
        };
        let started = started().saturating_mul(1000);
        for (run, noted, due, begun) in restarts {
            if started > noted {
                runner.over(&run, End::new(Kind::Succeeded, ""));
            } else if begun {
                runner.over(&run, End::failed("the device did not restart"));
            } else {
                runner.restarts.push((run, due));
            }
        }
        for run in interrupted {
            tracing::warn!(run, "a task was interrupted");
            runner.over(&run, End::failed("interrupted"));
        }
        runner.run().await;
    };
    Box::pin(async move {
        tokio::select! {
            () = runner => {}
            () = patcher => {}
        }
    })
}

fn open(directory: &Path) -> io::Result<Opened> {
    #[cfg(target_os = "linux")]
    if service::contained::has_units() {
        service::contained::end_unit("outpost-task-*.service");
    }
    let opened = Records::open(directory.to_owned(), link::clock_ms())?;
    protect(directory);
    // Scripts of runs that never ended.
    for entry in fs::read_dir(directory)?.flatten() {
        if entry.path().is_dir() {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
    Ok(opened)
}

/// Administrators can read the agent's directory; this one is for the system
/// account alone.
#[cfg(windows)]
fn protect(directory: &Path) {
    let system = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let tool = Path::new(&system).join("System32");
    // Anybody else, as in a test, would lock themselves out.
    let account = std::process::Command::new(tool.join("whoami.exe"))
        .args(["/user", "/fo", "csv", "/nh"])
        .output();
    if !account.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("\"S-1-5-18\"")) {
        return;
    }
    let done = std::process::Command::new(tool.join("icacls.exe"))
        .arg(directory)
        .args(["/inheritance:r", "/grant:r", "*S-1-5-18:(OI)(CI)F"])
        // The installer, which administrators run, has to see what is there,
        // take it back and delete it; but nobody reads it by chance.
        .args([
            "/grant:r",
            "*S-1-5-32-544:(OI)(CI)(DE,DC,RC,WDAC,WO,RA,REA,X,S)",
        ])
        .args(["/grant", "*S-1-5-32-544:(CI)(RD)", "/Q"])
        .output();
    if !done.is_ok_and(|o| o.status.success()) {
        tracing::warn!("cannot restrict who reads scripts");
    }
}

#[cfg(unix)]
fn protect(directory: &Path) {
    use std::os::unix::fs::PermissionsExt;

    if let Err(e) = fs::set_permissions(directory, fs::Permissions::from_mode(0o700)) {
        tracing::warn!(error = %e, "cannot restrict who reads scripts");
    }
}

/// How a run came to its end.
#[derive(Debug, Clone, PartialEq, Eq)]
struct End {
    kind: Kind,
    exit_code: Option<i32>,
    reason: String,
    output_bytes: u64,
    rows: Vec<RowState>,
}

impl End {
    fn new(kind: Kind, reason: impl Into<String>) -> Self {
        Self {
            kind,
            exit_code: None,
            reason: reason.into(),
            output_bytes: 0,
            rows: Vec::new(),
        }
    }

    fn failed(reason: impl Into<String>) -> Self {
        Self::new(Kind::Failed, reason)
    }
}

/// The run that is under way.
struct Current {
    run: String,
    /// Of a task.
    printer: Option<Printer>,
    stop: Option<Stop>,
    end: JoinHandle<End>,
    _turn: OwnedSemaphorePermit,
}

enum Stop {
    Task(oneshot::Sender<()>),
    /// The patcher ends it, once the update at hand is done.
    Updates,
}

/// When the agent ends, so does what it runs.
impl Drop for Current {
    fn drop(&mut self) {
        self.end.abort();
    }
}

struct Runner {
    with: Commands,
    directory: PathBuf,
    records: Records,
    /// A job whose parts are still arriving.
    coming: Option<JobContents>,
    waiting: VecDeque<String>,
    current: Option<Current>,
    watched: HashSet<String>,
    turn: Arc<Semaphore>,
    patching: mpsc::UnboundedSender<patcher::Message>,
    patcher_busy: watch::Receiver<bool>,
    /// Runs that restart the device, and when: in milliseconds since 1970.
    restarts: Vec<(String, i64)>,
}

async fn turn(turn: Arc<Semaphore>) -> OwnedSemaphorePermit {
    match turn.acquire_owned().await {
        Ok(turn) => turn,
        Err(_) => std::future::pending().await,
    }
}

async fn ended(current: &mut Option<Current>) -> (String, End) {
    let Some(c) = current else {
        return std::future::pending().await;
    };
    let end = (&mut c.end).await.unwrap_or_else(|e| {
        tracing::error!(error = %e, "running a task failed");
        End::failed("the agent failed while it ran")
    });
    let run = c.run.clone();
    *current = None;
    (run, end)
}

impl Runner {
    async fn run(mut self) {
        loop {
            let now = link::clock_ms();
            let restart = self.restarts.iter().map(|(_, due)| *due).min();
            let due = !self.waiting.is_empty() || restart.is_some_and(|due| due <= now);
            // Not all at once: the clock may be set.
            let later = restart.map_or(AGAIN, |due| {
                AGAIN.min(Duration::from_millis(
                    due.saturating_sub(now).max(0).unsigned_abs(),
                ))
            });
            let busy = self.current.is_some()
                || !self.waiting.is_empty()
                || *self.patcher_busy.borrow_and_update();
            self.with
                .busy
                .send_if_modified(|b| std::mem::replace(b, busy) != busy);
            tokio::select! {
                message = self.with.messages.recv() => match message {
                    Some(message) => self.heard(message),
                    None => return,
                },
                (run, end) = ended(&mut self.current) => self.over(&run, end),
                turn = turn(self.turn.clone()), if due && self.current.is_none() => {
                    self.next(turn);
                }
                () = tokio::time::sleep(later), if restart.is_some() && !due => {}
                Ok(()) = self.patcher_busy.changed() => {}
            }
        }
    }

    fn heard(&mut self, message: Body) {
        match message {
            Body::Job(job) => {
                self.coming = JobContents::new(job);
                self.arrived();
            }
            Body::JobPart(part) => {
                if let Some(coming) = &mut self.coming
                    && coming.add(&part)
                {
                    self.arrived();
                }
            }
            Body::CancelRun(c) => self.cancel(&c.run_id),
            Body::WatchRuns(w) => {
                self.watched = w.run_ids.into_iter().collect();
                if let Some(c) = &self.current
                    && let Some(printer) = &c.printer
                {
                    printer.watch(self.watched.contains(&c.run));
                }
            }
            Body::UpdatePolicy(p) => self.patch(patcher::Message::Policy(p)),
            Body::UpdateReportWanted(_) => self.patch(patcher::Message::ReportWanted),
            _ => {}
        }
    }

    fn patch(&self, message: patcher::Message) {
        let _ = self.patching.send(message);
    }

    fn say(&self, state: RunState) {
        self.with.queues.push(record::Body::RunState(state));
    }

    fn say_again(&self, run: &str) {
        if let Some(state) = self.records.report(run) {
            self.say(state);
        }
    }

    /// Looks at a job once all of it is here.
    fn arrived(&mut self) {
        let Some(content) = self.coming.as_ref().and_then(JobContents::whole) else {
            return;
        };
        let Some(coming) = &self.coming else { return };
        let checked = self.check(&coming.job, content);
        let (run, content) = (coming.job.run_id.clone(), content.to_vec());
        self.coming = None;
        if let Err(reason) = checked {
            tracing::error!(run, reason, "refused a task");
            self.with.outbox.push(CommandRefused {
                purpose: command_refused::Purpose::Job.into(),
                id: run,
                reason,
            });
            return;
        }
        // The server did not hear that it is here.
        if self.records.get(&run).is_some() {
            self.say_again(&run);
            return;
        }
        if let Err(e) = self.records.hold(&run, link::clock_ms(), &content) {
            // Not confirmed, so it comes again.
            tracing::error!(run, error = %e, "cannot keep a task");
            return;
        }
        tracing::info!(run, "a task is here");
        self.say_again(&run);
        self.waiting.push_back(run);
    }

    fn check(&self, job: &Job, content: &[u8]) -> Result<(), String> {
        if !is_id(&job.run_id) {
            return Err("it has no proper id".into());
        }
        let identity = Identity::load(&self.with.identity).map_err(|e| e.to_string())?;
        let key = identity
            .command_key
            .ok_or("this device does not know the server's command key")?;
        Command {
            purpose: Purpose::Job,
            device_id: &identity.device_id,
            id: &job.run_id,
            expires_at: job.expires_at,
            content,
        }
        .verify(&key, &job.signature, link::clock_ms() / 1000)
        .map_err(|e| e.to_string())
    }

    fn cancel(&mut self, run: &str) {
        if let Some(c) = self.current.as_mut().filter(|c| c.run == run) {
            match c.stop.take() {
                Some(Stop::Task(stop)) => {
                    let _ = stop.send(());
                }
                Some(Stop::Updates) => self.patch(patcher::Message::Stop(run.to_owned())),
                None => {}
            }
            return;
        }
        match self.records.get(run) {
            Some(State::Ended { .. }) => self.say_again(run),
            // Also one that is not here: should it still come, it is over.
            _ if is_id(run) => {
                self.waiting.retain(|w| w != run);
                self.restarts.retain(|(r, _)| r != run);
                self.over(run, End::new(Kind::Cancelled, ""));
            }
            _ => {}
        }
    }

    /// Notes and says how a run ended.
    fn over(&mut self, run: &str, end: End) {
        tracing::info!(run, kind = ?end.kind, reason = end.reason, "a task ended");
        let now = link::clock_ms();
        // Said first: if this process ends in between, "interrupted" follows,
        // which the server then ignores.
        self.say(RunState {
            run_id: run.to_owned(),
            kind: end.kind.into(),
            at_ms: now,
            exit_code: end.exit_code,
            reason: end.reason.clone(),
            output_bytes: end.output_bytes,
            rows: end.rows,
        });
        let state = State::Ended {
            kind: end.kind.into(),
            exit_code: end.exit_code,
            reason: end.reason,
            output_bytes: end.output_bytes,
        };
        if let Err(e) = self.records.note(run, now, state) {
            tracing::warn!(run, error = %e, "cannot note how a task ended");
        }
    }

    /// Starts the next run. None is under way.
    fn next(&mut self, turn: OwnedSemaphorePermit) {
        let now = link::clock_ms();
        let run = if let Some(run) = self.waiting.pop_front() {
            self.start(&run, turn).map_err(|end| (run, end))
        } else if let Some(at) = self.restarts.iter().position(|(_, due)| *due <= now) {
            let (run, _) = self.restarts.remove(at);
            self.restart(&run, turn).map_err(|end| (run, end))
        } else {
            return;
        };
        if let Err((run, end)) = run {
            self.over(&run, end);
        }
    }

    /// Hands something to the patcher.
    fn order(&mut self, run: &str, what: What, turn: OwnedSemaphorePermit) {
        let restarts = what == What::Restart;
        let (done, answer) = oneshot::channel();
        self.patch(patcher::Message::Order(Order {
            run: run.to_owned(),
            what,
            done,
        }));
        self.current = Some(Current {
            run: run.to_owned(),
            printer: None,
            stop: (!restarts).then_some(Stop::Updates),
            end: tokio::spawn(async move {
                match answer.await {
                    Ok(Answer::Succeeded(_)) if restarts => {
                        tokio::time::sleep(RESTARTS_WITHIN).await;
                        End::failed("the device did not restart")
                    }
                    Ok(Answer::Succeeded(what)) => End::new(Kind::Succeeded, what),
                    Ok(Answer::Failed(why)) => End::failed(why),
                    Ok(Answer::Skipped(why)) => End::new(Kind::Skipped, why),
                    Ok(Answer::Cancelled) => End::new(Kind::Cancelled, ""),
                    Err(_) => End::failed("the agent failed while it worked with the updates"),
                }
            }),
            _turn: turn,
        });
    }

    fn restart(&mut self, run: &str, turn: OwnedSemaphorePermit) -> Result<(), End> {
        let now = link::clock_ms();
        // Afterwards it is known whether it did, and it is not done again.
        self.records
            .note(
                run,
                now,
                State::Restart {
                    due: now,
                    begun: true,
                },
            )
            .map_err(|e| End::failed(format!("it could not start: {e}")))?;
        tracing::info!(run, "restarting the device");
        self.order(run, What::Restart, turn);
        Ok(())
    }

    fn start(&mut self, run: &str, turn: OwnedSemaphorePermit) -> Result<(), End> {
        let failed = |e: &dyn std::fmt::Display| End::failed(format!("it could not start: {e}"));
        let content = self.records.content(run).map_err(|e| failed(&e))?;
        let content = JobContent::decode(&*content).map_err(|e| failed(&e))?;
        let now = link::clock_ms();
        let what = match content.kind() {
            job_content::Kind::Assess => What::Assess,
            job_content::Kind::InstallAll => What::InstallAll,
            job_content::Kind::Install => What::Install(
                content
                    .updates
                    .into_iter()
                    .map(|u| updates::UpdateId {
                        id: u.id,
                        revision: u.revision,
                    })
                    .collect(),
            ),
            job_content::Kind::Restart => {
                let due = now + i64::from(content.delay_seconds) * 1000;
                self.records
                    .note(run, now, State::Restart { due, begun: false })
                    .map_err(|e| failed(&e))?;
                self.say_again(run);
                self.restarts.push((run.to_owned(), due));
                return Ok(());
            }
            _ => return self.start_task(run, content, turn),
        };
        self.records
            .note(run, now, State::Started)
            .map_err(|e| failed(&e))?;
        self.say_again(run);
        self.order(run, what, turn);
        Ok(())
    }

    fn start_task(
        &mut self,
        run: &str,
        content: JobContent,
        turn: OwnedSemaphorePermit,
    ) -> Result<(), End> {
        let allowed = self
            .with
            .policy
            .borrow()
            .as_ref()
            .is_some_and(|p| p.scripts);
        if !allowed {
            return Err(End::new(
                Kind::Skipped,
                "this device's policy has Scripts off",
            ));
        }
        let failed = |e: &dyn std::fmt::Display| End::failed(format!("it could not start: {e}"));
        let work = Work::new(content)?;
        let directory = Private::new(self.directory.join(run)).map_err(|e| failed(&e))?;
        // From here on it never starts again.
        self.records
            .note(run, link::clock_ms(), State::Started)
            .map_err(|e| failed(&e))?;
        self.say_again(run);
        tracing::info!(run, "a task starts");
        let watched = self.watched.contains(run);
        let printer = Printer::new(
            run,
            self.with.outbox.clone(),
            self.with.queues.clone(),
            watched,
        );
        let editor = matches!(work.kind, WorkKind::Editor(_));
        let shells = Shells::new(
            run,
            directory,
            printer.clone(),
            work.secrets.clone(),
            editor,
        );
        let (stop, stopped) = oneshot::channel();
        self.current = Some(Current {
            run: run.to_owned(),
            printer: Some(printer),
            stop: Some(Stop::Task(stop)),
            end: tokio::spawn(work.run(shells, stopped)),
            _turn: turn,
        });
        Ok(())
    }
}

enum WorkKind {
    Script(Shell, String),
    Editor(Box<Document>),
}

/// What a run is to do.
struct Work {
    kind: WorkKind,
    variables: Variables,
    secrets: Vec<String>,
    limit: Duration,
}

impl Work {
    fn new(content: JobContent) -> Result<Self, End> {
        let kind = match content.kind() {
            job_content::Kind::Bash => WorkKind::Script(Shell::Bash, content.task),
            job_content::Kind::Batch => WorkKind::Script(Shell::Batch, content.task),
            job_content::Kind::Powershell => WorkKind::Script(Shell::Powershell, content.task),
            job_content::Kind::Editor => {
                WorkKind::Editor(Box::new(serde_json::from_str(&content.task).map_err(
                    |_| End::failed("this agent does not know everything the task does"),
                )?))
            }
            job_content::Kind::Unspecified
            | job_content::Kind::Assess
            | job_content::Kind::InstallAll
            | job_content::Kind::Install
            | job_content::Kind::Restart => {
                return Err(End::failed("this agent does not know this kind of task"));
            }
        };
        if let WorkKind::Script(shell, _) = &kind
            && !shell.runs_on(this_system())
        {
            return Err(End::new(Kind::Skipped, "the task is not for this system"));
        }
        let mut variables = Variables::default();
        let mut secrets = Vec::new();
        for v in content.variables {
            variables.set(&v.name, &v.value);
            if v.secret {
                // Scripts print a value of several lines line by line.
                if v.value.contains('\n') {
                    secrets.extend(v.value.lines().map(str::to_owned));
                }
                secrets.push(v.value);
            }
        }
        Ok(Self {
            kind,
            variables,
            secrets,
            limit: Duration::from_secs(content.timeout_seconds.max(1).into()),
        })
    }

    async fn run(self, mut shells: Shells, stop: oneshot::Receiver<()>) -> End {
        let printer = shells.printer.clone();
        let showing = async {
            let mut tick = interval(LIVE_OUTPUT_EVERY);
            tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
            let mut n = 0;
            loop {
                tick.tick().await;
                printer.show();
                n = (n + 1) % KEEP_EVERY;
                if n == 0 {
                    printer.keep();
                }
            }
        };
        let limit = Instant::now() + self.limit;
        let mut interpreter = Interpreter::new(this_system(), self.variables.clone());
        let stopped = async {
            // Without a sender nobody can stop it any more.
            if stop.await.is_err() {
                std::future::pending::<()>().await;
            }
        };
        let mut end = {
            let work = async {
                match &self.kind {
                    WorkKind::Editor(document) => interpreter.run(document, &mut shells).await,
                    WorkKind::Script(shell, text) => {
                        script(&mut shells, *shell, text, &self.variables).await
                    }
                }
            };
            tokio::select! {
                biased;
                () = stopped => End::new(Kind::Cancelled, ""),
                () = sleep_until(limit) => {
                    End::new(Kind::TimedOut, format!("it took longer than {}", span(self.limit)))
                }
                outcome = work => match outcome {
                    Outcome::Succeeded(message) => End {
                        exit_code: matches!(self.kind, WorkKind::Script(..)).then_some(0),
                        ..End::new(Kind::Succeeded, message)
                    },
                    Outcome::Failed { reason, exit_code } => End {
                        exit_code,
                        ..End::failed(reason)
                    },
                },
                () = showing => End::failed("the agent failed while it ran"),
            }
        };
        shells.end().await;
        end.reason = task::shorten(&shells.mask(&end.reason), 1000).to_owned();
        end.rows = interpreter.rows.iter().map(row).collect();
        shells.printer.finish();
        end.output_bytes = shells.printer.bytes();
        end
    }
}

/// Runs a plain script.
async fn script(shells: &mut Shells, shell: Shell, text: &str, variables: &Variables) -> Outcome {
    let ended = shells
        .run(Script {
            row: "",
            shell,
            text,
            environment: variables.environment(),
            timeout: None,
        })
        .await;
    match ended.exit {
        Exit::Code(0) => Outcome::Succeeded(String::new()),
        Exit::Code(code) => Outcome::Failed {
            reason: String::new(),
            exit_code: Some(code),
        },
        Exit::Failed(why) => Outcome::Failed {
            reason: format!("it could not run: {why}"),
            exit_code: None,
        },
        Exit::TimedOut => Outcome::Failed {
            reason: "it took too long".into(),
            exit_code: None,
        },
    }
}

fn row(r: &RowReport) -> RowState {
    RowState {
        row_id: r.row.clone(),
        result: match r.result {
            RowResult::Succeeded => row_state::Result::Succeeded,
            RowResult::Failed => row_state::Result::Failed,
            RowResult::Skipped => row_state::Result::Skipped,
        }
        .into(),
        tries: r.tries,
        rounds: r.rounds,
        exit_code: r.exit_code,
    }
}

fn span(limit: Duration) -> String {
    let seconds = limit.as_secs();
    let (n, unit) = match seconds {
        s if s % 3600 == 0 => (s / 3600, "hour"),
        s if s % 60 == 0 => (s / 60, "minute"),
        s => (s, "second"),
    };
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests;
