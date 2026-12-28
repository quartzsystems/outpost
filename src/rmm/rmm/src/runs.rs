// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What devices say of their runs: stored in batches, acknowledged, and
//! passed on to whoever is watching.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use db::jobs::{Changed, Report};
use http::agents::Peer;
use model::{AgentKind, CompanyId, DeviceId, JobId, OffsetDateTime, RunId, RunStatus, SessionId};
use serde_json::json;
use tokio::{
    sync::{Notify, mpsc},
    time::{Instant, MissedTickBehavior, interval, sleep, timeout_at},
};
use wire::{Acknowledge, Queue, Records, record, row_state, run_state};

use crate::{Rmm, events::Event, jobs::OutputPiece, metrics::clean_to};

/// Messages that wait to be written. A device whose message finds no place
/// waits, and says nothing else meanwhile.
const WAITING: usize = 4096;
/// Records are gathered for this long, and at most so many messages.
const GATHER: Duration = Duration::from_millis(30);
const AT_ONCE: usize = 500;
/// Counts of a job that changes all the time are told this often.
const COUNT_EVERY: Duration = Duration::from_millis(300);
/// Old output is looked for this often.
const CLEAN_EVERY: Duration = Duration::from_secs(60 * 60);
/// Without being asked again, an output page is taken for closed.
const LEASE: Duration = Duration::from_secs(30);
/// The runs one session watches at once.
pub const MAX_WATCHED: usize = 20;

pub type Reported = (Peer, Records);

pub fn channel() -> (mpsc::Sender<Reported>, mpsc::Receiver<Reported>) {
    mpsc::channel(WAITING)
}

/// Whose output is watched by which session, and until when.
#[derive(Clone, Default)]
pub struct Watching(Arc<Mutex<Watched>>);

type Watched = HashMap<RunId, (DeviceId, HashMap<SessionId, Instant>)>;

impl Watching {
    fn runs(&self) -> MutexGuard<'_, Watched> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// This session now watches these runs and no others. Returns the devices
    /// to tell.
    pub fn watch(&self, session: SessionId, wanted: &[(RunId, DeviceId)]) -> HashSet<DeviceId> {
        let mut runs = self.runs();
        let mut changed = HashSet::new();
        for (run, (device, sessions)) in runs.iter_mut() {
            if !wanted.iter().any(|(w, _)| w == run) && sessions.remove(&session).is_some() {
                changed.insert(*device);
            }
        }
        let until = Instant::now() + LEASE;
        for (run, device) in wanted {
            let (_, sessions) = runs
                .entry(*run)
                .or_insert_with(|| (*device, HashMap::new()));
            // Also for one more: the device then repeats the latest output.
            if sessions.insert(session, until).is_none() {
                changed.insert(*device);
            }
        }
        runs.retain(|_, (_, sessions)| !sessions.is_empty());
        changed
    }

    pub fn watches(&self, run: RunId, session: SessionId) -> bool {
        self.runs()
            .get(&run)
            .and_then(|(_, s)| s.get(&session))
            .is_some_and(|until| *until > Instant::now())
    }

    fn is_watched(&self, run: RunId) -> bool {
        self.runs().contains_key(&run)
    }

    fn sweep(&self) -> HashSet<DeviceId> {
        let now = Instant::now();
        let mut changed = HashSet::new();
        self.runs().retain(|_, (device, sessions)| {
            sessions.retain(|_, until| *until > now);
            if sessions.is_empty() {
                changed.insert(*device);
            }
            !sessions.is_empty()
        });
        changed
    }

    fn of(&self, device: DeviceId) -> Vec<String> {
        self.runs()
            .iter()
            .filter(|(_, (d, _))| *d == device)
            .map(|(run, _)| run.to_string())
            .collect()
    }
}

/// Jobs whose counts changed since they were last told.
#[derive(Clone, Default)]
pub struct Counting(Arc<(Mutex<HashSet<JobId>>, Notify)>);

impl Counting {
    fn jobs(&self) -> MutexGuard<'_, HashSet<JobId>> {
        self.0.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}

fn text(s: &str) -> String {
    s.replace('\0', "")
}

/// Adds what one record says to its run's report.
fn add(peer: Peer, body: record::Body, reports: &mut BTreeMap<(DeviceId, RunId), Report>) {
    let run = |id: &str| id.parse::<RunId>().ok().map(|run| (peer.device, run));
    match body {
        record::Body::RunState(s) => {
            let Some(run) = run(&s.run_id) else { return };
            let now = OffsetDateTime::now_utc();
            let at = peer.time(s.at_ms).map_or(now, |t| t.min(now));
            let status = match s.kind() {
                run_state::Kind::Held => RunStatus::Sent,
                run_state::Kind::Started => RunStatus::Running,
                run_state::Kind::Succeeded => RunStatus::Succeeded,
                run_state::Kind::Failed => RunStatus::Failed,
                run_state::Kind::TimedOut => RunStatus::TimedOut,
                run_state::Kind::Cancelled => RunStatus::Cancelled,
                run_state::Kind::Skipped => RunStatus::Skipped,
                run_state::Kind::Unspecified => return,
            };
            let report = reports.entry(run).or_default();
            if report.status.is_some_and(RunStatus::is_over) {
                return;
            }
            report.status = Some(status);
            match status {
                RunStatus::Sent => report.sent_at = Some(at),
                RunStatus::Running => report.started_at = Some(at),
                _ => report.finished_at = Some(at),
            }
            report.exit_code = s.exit_code;
            report.reason = clean_to(&s.reason, 1000);
            report.output_bytes = report
                .output_bytes
                .max(i64::try_from(s.output_bytes).unwrap_or(0));
            if !s.rows.is_empty() {
                let rows: Vec<_> = s
                    .rows
                    .iter()
                    .take(task::MAX_ROWS)
                    .map(|r| {
                        json!({
                            "row_id": clean_to(&r.row_id, 64),
                            "result": match r.result() {
                                row_state::Result::Succeeded => "succeeded",
                                row_state::Result::Failed => "failed",
                                _ => "skipped",
                            },
                            "tries": r.tries,
                            "rounds": r.rounds,
                            "exit_code": r.exit_code,
                        })
                    })
                    .collect();
                report.rows = Some(json!(rows));
            }
        }
        record::Body::RunOutput(o) => {
            let (Some(run), Ok(position)) = (run(&o.run_id), i64::try_from(o.position)) else {
                return;
            };
            let report = reports.entry(run).or_default();
            let end = position.saturating_add(i64::try_from(o.text.len()).unwrap_or(0));
            report.output_bytes = report.output_bytes.max(end);
            report
                .output
                .push((position, clean_to(&o.row_id, 64), text(&o.text)));
        }
        _ => {}
    }
}

impl Rmm {
    /// Hands what a device said of its runs to the writer, which acknowledges
    /// it once stored.
    pub(crate) async fn take_runs(&self, peer: Peer, records: Records) {
        if !records.records.is_empty() {
            let _ = self.reported.send((peer, records)).await;
        }
    }

    /// Writes what devices say of their runs, all of it that arrives within a
    /// moment at once. The only task that does.
    pub(crate) async fn write_runs(self, mut reported: mpsc::Receiver<Reported>) {
        let mut messages = Vec::new();
        loop {
            if reported.recv_many(&mut messages, AT_ONCE).await == 0 {
                return;
            }
            let until = Instant::now() + GATHER;
            while messages.len() < AT_ONCE {
                let room = AT_ONCE - messages.len();
                match timeout_at(until, reported.recv_many(&mut messages, room)).await {
                    Ok(n) if n > 0 => {}
                    _ => break,
                }
            }
            if let Err(e) = self.store_runs(&messages).await {
                tracing::warn!(error = %e, "storing what became of runs failed");
                // One of them may be the reason.
                if messages.len() > 1 && e.is_refusal() {
                    for message in &messages {
                        if let Err(e) = self.store_runs(std::slice::from_ref(message)).await {
                            tracing::warn!(error = %e, device = %message.0.device,
                                "storing what became of a device's runs failed");
                        }
                    }
                }
            }
            messages.clear();
        }
    }

    /// A device will not take a run: it would only refuse it again. One it has
    /// already goes on, for then this was not from here.
    pub(crate) async fn run_refused(
        &self,
        peer: Peer,
        run: RunId,
        reason: &str,
    ) -> Result<(), db::Error> {
        let mut tx = self.pool.begin().await?;
        match db::jobs::run(&mut *tx, run).await {
            Ok(r) if r.status == RunStatus::Queued => {}
            Ok(_) | Err(db::Error::NotFound) => return Ok(()),
            Err(e) => return Err(e),
        }
        let report = Report {
            status: Some(RunStatus::Failed),
            finished_at: Some(OffsetDateTime::now_utc()),
            reason: format!("the device refused it: {}", clean_to(reason, 500)),
            ..Report::default()
        };
        let reports = BTreeMap::from([((peer.device, run), report)]);
        let changed = db::jobs::report(&mut tx, &reports).await?;
        tx.commit().await?;
        self.runs_changed(&changed);
        Ok(())
    }

    async fn store_runs(&self, messages: &[Reported]) -> Result<(), db::Error> {
        let numbers: Vec<(DeviceId, i64, i64)> = messages
            .iter()
            .flat_map(|(peer, m)| {
                m.records.iter().map(|r| {
                    (
                        peer.device,
                        m.queue_id.cast_signed(),
                        r.sequence.cast_signed(),
                    )
                })
            })
            .collect();
        let mut tx = self.pool.begin().await?;
        let new = db::metrics::new_run_records(&mut tx, &numbers).await?;
        let mut reports = BTreeMap::new();
        let records = messages
            .iter()
            .flat_map(|(peer, m)| m.records.iter().map(move |r| (*peer, r)));
        for ((peer, record), new) in records.zip(new) {
            if let Some(body) = record.body.clone().filter(|_| new) {
                add(peer, body, &mut reports);
            }
        }
        let changed = db::jobs::report(&mut tx, &reports).await?;
        tx.commit().await?;
        for (peer, m) in messages {
            if let Some(last) = m.records.last() {
                self.agents.say(
                    peer.device,
                    AgentKind::Rmm,
                    Acknowledge {
                        queue: Queue::Runs.into(),
                        queue_id: m.queue_id,
                        sequence: last.sequence,
                    },
                );
            }
        }
        // Output first: a run that is over has all of it.
        let companies: HashMap<DeviceId, CompanyId> = messages
            .iter()
            .map(|(p, _)| (p.device, p.company))
            .collect();
        for ((device, run), report) in reports {
            if !report.output.is_empty()
                && self.watching.is_watched(run)
                && let Some(company) = companies.get(&device)
            {
                self.publish(Event::Output {
                    run,
                    company: *company,
                    pieces: report
                        .output
                        .into_iter()
                        .map(|(position, row_id, text)| OutputPiece {
                            position,
                            row_id,
                            text,
                        })
                        .collect(),
                });
            }
        }
        self.runs_changed(&changed);
        Ok(())
    }

    /// What watched runs print, straight from the device.
    pub(crate) fn live_output(&self, peer: Peer, output: wire::LiveOutput) {
        let mut of: HashMap<RunId, Vec<OutputPiece>> = HashMap::new();
        for p in output.pieces {
            if let (Ok(run), Ok(position)) = (p.run_id.parse::<RunId>(), p.position.try_into())
                && self.watching.is_watched(run)
            {
                of.entry(run).or_default().push(OutputPiece {
                    position,
                    row_id: clean_to(&p.row_id, 64),
                    text: text(&p.text),
                });
            }
        }
        for (run, pieces) in of {
            self.publish(Event::Output {
                run,
                company: peer.company,
                pieces: pieces.into(),
            });
        }
    }

    /// Tells whoever is watching of runs that changed, and has devices stop
    /// those that should not go on.
    pub(crate) fn runs_changed(&self, changed: &[Changed]) {
        if changed.is_empty() {
            return;
        }
        for c in changed.iter().filter(|c| c.stop) {
            self.stop_runs(c.run.device, [c.run.run]);
        }
        self.counting
            .jobs()
            .extend(changed.iter().map(|c| c.run.job));
        self.counting.0.1.notify_one();
        self.publish(Event::Runs(changed.into()));
    }

    /// Tells how many runs of a job are where, not more often than somebody
    /// can read it.
    pub(crate) async fn count_jobs(self) {
        loop {
            self.counting.0.1.notified().await;
            sleep(COUNT_EVERY).await;
            let jobs: Vec<JobId> = std::mem::take(&mut *self.counting.jobs())
                .into_iter()
                .collect();
            match db::jobs::counts(&self.pool, &jobs).await {
                Ok(counts) => {
                    for (job, counts) in counts {
                        self.publish(Event::Job {
                            job,
                            counts: counts.into(),
                        });
                    }
                }
                Err(e) => tracing::warn!(error = %e, "counting a job's runs failed"),
            }
        }
    }

    /// Has a device send what these runs print as they do.
    pub(crate) fn tell_watched(&self, device: DeviceId) {
        self.agents.say(
            device,
            AgentKind::Rmm,
            wire::WatchRuns {
                run_ids: self.watching.of(device),
            },
        );
    }

    /// Forgets output pages that were closed, and removes old output.
    pub(crate) async fn tidy_runs(self) {
        let mut sweep = interval(Duration::from_secs(5));
        let mut clean = interval(CLEAN_EVERY);
        clean.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = sweep.tick() => {
                    for device in self.watching.sweep() {
                        self.tell_watched(device);
                    }
                }
                _ = clean.tick() => self.remove_old_output().await,
                () = self.output_days_changed.notified() => self.remove_old_output().await,
            }
        }
    }

    async fn remove_old_output(&self) {
        let removed = async {
            let days = db::settings::tasks(&self.pool).await?.output_days;
            let mut removed = 0;
            loop {
                let mut tx = self.pool.begin().await?;
                let n = db::jobs::remove_output(&mut tx, days).await?;
                tx.commit().await?;
                removed += n;
                if n == 0 {
                    return Ok::<_, db::Error>(removed);
                }
            }
        };
        match removed.await {
            Ok(0) => {}
            Ok(runs) => tracing::info!(runs, "removed the output of old runs"),
            Err(e) => tracing::error!(error = %e, "removing old output failed"),
        }
    }
}
