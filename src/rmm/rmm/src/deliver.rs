// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Bringing runs to their devices: signed, at a limited rate, again until the
//! device says that it holds them, and not beyond the job's expiry.

use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    time::Duration,
};

use db::jobs::What;
use model::{AgentKind, DeviceId, JobId, RunId, TaskContent, TaskKind, TaskVersionId};
use signing::{Command, Purpose};
use tokio::{
    sync::mpsc,
    time::{Instant, MissedTickBehavior, interval, sleep},
};
use wire::{Job, JobContent, Message, UpdateRef, Variable, job_content};

use crate::{
    Rmm,
    start::{open_secrets, stored_parameters},
};

/// What there is to deliver.
#[derive(Debug, Clone, Copy)]
pub enum Deliver {
    /// A job was made.
    Job(JobId),
    /// A device connected and takes this server's commands.
    Device(DeviceId),
}

/// How often expired jobs are ended, and unconfirmed runs looked for.
const SWEEP_EVERY: Duration = Duration::from_secs(5);
/// A connected device has this long to confirm a run before it is sent again.
const AGAIN_AFTER: Duration = Duration::from_secs(30);
/// Sending pauses this long after so many runs or bytes: 2,000 devices have a
/// small job within two seconds, and a large one does not fill the memory.
const PAUSE: Duration = Duration::from_millis(50);
const RUNS_AT_ONCE: usize = 100;
const BYTES_AT_ONCE: usize = 16 << 20;

pub type Deliveries = mpsc::UnboundedSender<Deliver>;

/// Sends jobs. The only task that does.
struct Courier {
    rmm: Rmm,
    /// When a run was last sent to a connected device.
    offered: HashMap<RunId, Instant>,
}

impl Rmm {
    /// Sends a job that was committed to those of its devices that are
    /// connected.
    pub(crate) fn deliver_job(&self, job: JobId) {
        let _ = self.deliveries.send(Deliver::Job(job));
    }

    pub(crate) async fn deliver(self, mut wanted: mpsc::UnboundedReceiver<Deliver>) {
        let mut courier = Courier {
            rmm: self,
            offered: HashMap::new(),
        };
        let mut sweep = interval(SWEEP_EVERY);
        sweep.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut next = Vec::new();
        loop {
            let result = tokio::select! {
                n = wanted.recv_many(&mut next, 1000) => {
                    if n == 0 {
                        return;
                    }
                    courier.bring(&std::mem::take(&mut next)).await
                }
                _ = sweep.tick() => courier.sweep().await,
            };
            // The next sweep finds what was not sent.
            if let Err(e) = result {
                tracing::warn!(error = %e, "sending jobs failed");
            }
        }
    }

    /// Has a device stop these runs.
    pub(crate) fn stop_runs(&self, device: DeviceId, runs: impl IntoIterator<Item = RunId>) {
        for run in runs {
            self.agents.say(
                device,
                AgentKind::Rmm,
                wire::CancelRun {
                    run_id: run.to_string(),
                },
            );
        }
    }
}

impl Courier {
    async fn bring(&mut self, wanted: &[Deliver]) -> Result<(), db::Error> {
        let mut devices = Vec::new();
        for w in wanted {
            match w {
                Deliver::Job(job) => {
                    let runs = self.pending(None, Some(*job)).await?;
                    self.send(runs).await?;
                }
                Deliver::Device(device) => devices.push(*device),
            }
        }
        if devices.is_empty() {
            return Ok(());
        }
        for device in &devices {
            let stop = db::jobs::to_cancel(&self.rmm.pool, *device).await?;
            self.rmm.stop_runs(*device, stop);
        }
        let runs = self.pending(Some(&devices), None).await?;
        // On another connection, if at all.
        for run in &runs {
            self.offered.remove(&run.run);
        }
        self.send(runs).await
    }

    /// Ends what expired, and sends again what no device confirmed.
    async fn sweep(&mut self) -> Result<(), db::Error> {
        let mut tx = self.rmm.pool.begin().await?;
        let expired = db::jobs::expire(&mut tx).await?;
        tx.commit().await?;
        self.rmm.runs_changed(&expired);
        self.offered.retain(|_, at| at.elapsed() < AGAIN_AFTER);
        let online: Vec<DeviceId> = self
            .rmm
            .agents
            .online()
            .into_iter()
            .filter(|(_, agent)| *agent == AgentKind::Rmm)
            .map(|(device, _)| device)
            .collect();
        if online.is_empty() {
            return Ok(());
        }
        let runs = self.pending(Some(&online), None).await?;
        self.send(runs).await
    }

    async fn pending(
        &self,
        devices: Option<&[DeviceId]>,
        job: Option<JobId>,
    ) -> Result<Vec<db::jobs::Pending>, db::Error> {
        let key = self.rmm.command_keys.public().to_bytes();
        db::jobs::pending(&self.rmm.pool, &key, devices, job).await
    }

    async fn send(&mut self, runs: Vec<db::jobs::Pending>) -> Result<(), db::Error> {
        let runs: Vec<_> = runs
            .into_iter()
            .filter(|r| {
                !self.offered.contains_key(&r.run)
                    && self.rmm.agents.is_online(r.device, AgentKind::Rmm)
            })
            .collect();
        if runs.is_empty() {
            return Ok(());
        }
        let wanted: HashSet<TaskVersionId> = runs
            .iter()
            .filter_map(|r| match r.what {
                What::Task { version, .. } => Some(version),
                _ => None,
            })
            .collect();
        let wanted: Vec<TaskVersionId> = wanted.into_iter().collect();
        let tasks: HashMap<TaskVersionId, JobContent> =
            db::tasks::versions_by_id(&self.rmm.pool, &wanted)
                .await?
                .into_iter()
                .map(|v| (v.id, content(&v.input)))
                .collect();
        // Of the job: the same for all its devices.
        let mut parameters: HashMap<JobId, Option<Vec<Variable>>> = HashMap::new();
        let (mut count, mut bytes) = (0, 0);
        for run in runs {
            let given = match parameters.entry(run.job) {
                Entry::Occupied(e) => e.into_mut(),
                Entry::Vacant(e) => e.insert(self.variables(&run)),
            };
            let task = match &run.what {
                What::Task { version, .. } => tasks.get(version).cloned(),
                other => Some(order(other)),
            };
            let (Some(mut content), Some(given)) = (task, given) else {
                continue;
            };
            content.variables = given.clone();
            content
                .variables
                .extend(run.about.into_iter().map(|(name, value)| Variable {
                    name: name.to_owned(),
                    value,
                    secret: false,
                }));
            let content = content.encode_to_vec();
            self.offered.insert(run.run, Instant::now());
            if !self.say(run.device, run.run, &content) {
                continue;
            }
            count += 1;
            bytes += content.len();
            if count >= RUNS_AT_ONCE || bytes >= BYTES_AT_ONCE {
                sleep(PAUSE).await;
                (count, bytes) = (0, 0);
            }
        }
        Ok(())
    }

    /// Signs one for its device and sends it; false if it is gone.
    fn say(&self, device: DeviceId, run: RunId, content: &[u8]) -> bool {
        let Some(expires_at) =
            self.rmm
                .agents
                .until(device, AgentKind::Rmm, wire::COMMAND_GOOD_FOR)
        else {
            return false;
        };
        let run = run.to_string();
        let signature = self.rmm.command_keys.sign(&Command {
            purpose: Purpose::Job,
            device_id: &device.to_string(),
            id: &run,
            expires_at,
            content,
        });
        for message in Job::split(&run, expires_at, signature, content) {
            self.rmm.agents.say(device, AgentKind::Rmm, message);
        }
        true
    }

    /// The parameters of a run's job. `None` if its secrets do not open: then
    /// it is not sent, and expires.
    fn variables(&self, run: &db::jobs::Pending) -> Option<Vec<Variable>> {
        let secrets = open_secrets(
            &self.rmm.command_keys,
            run.job.as_uuid(),
            run.secrets.as_deref(),
        )
        .inspect_err(|e| tracing::error!(job = %run.job, error = e, "a job cannot be sent"))
        .ok()?;
        Some(
            stored_parameters(run.parameters.clone())
                .into_iter()
                .map(|p| Variable {
                    value: if p.secret {
                        secrets.get(&p.name).cloned().unwrap_or_default()
                    } else {
                        p.value.unwrap_or_default()
                    },
                    name: p.name,
                    secret: p.secret,
                })
                .collect(),
        )
    }
}

/// What is not a task, as a device gets it.
fn order(what: &What) -> JobContent {
    let (kind, updates, delay) = match what {
        What::Task { .. } => (job_content::Kind::Unspecified, &[][..], 0),
        What::Assess => (job_content::Kind::Assess, &[][..], 0),
        What::InstallAll => (job_content::Kind::InstallAll, &[][..], 0),
        What::Install(updates) => (job_content::Kind::Install, &updates[..], 0),
        What::Restart { delay_seconds } => (job_content::Kind::Restart, &[][..], *delay_seconds),
    };
    JobContent {
        kind: kind.into(),
        updates: updates
            .iter()
            .map(|(id, revision)| UpdateRef {
                id: id.to_string(),
                revision: *revision,
            })
            .collect(),
        delay_seconds: delay.unsigned_abs(),
        ..JobContent::default()
    }
}

/// A task as a device gets it, without variables.
fn content(input: &model::TaskInput) -> JobContent {
    let kind = match input.content.kind() {
        TaskKind::Bash => job_content::Kind::Bash,
        TaskKind::Batch => job_content::Kind::Batch,
        TaskKind::Powershell => job_content::Kind::Powershell,
        TaskKind::Editor => job_content::Kind::Editor,
    };
    JobContent {
        kind: kind.into(),
        task: match &input.content {
            TaskContent::Script(_, script) => script.clone(),
            TaskContent::Editor(document) => serde_json::to_string(document).unwrap_or_default(),
        },
        timeout_seconds: input.timeout,
        ..JobContent::default()
    }
}
