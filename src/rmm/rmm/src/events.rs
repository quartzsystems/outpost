// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The stream of device changes the web app keeps its tables current with.

use std::{
    collections::{BTreeSet, HashSet},
    convert::Infallible,
    sync::Arc,
    time::Duration,
};

use authz::{Action, Resource};
use axum::{
    extract::State,
    http::{HeaderName, HeaderValue},
    response::{
        IntoResponse, Response,
        sse::{self, KeepAlive, Sse},
    },
};
use futures_util::stream;
use http::{
    ApiResult, CurrentSession, Problem,
    agents::{DeviceChange, DeviceEvent},
};
use model::{CompanyAccess, CompanyId, DeviceId, JobId, OffsetDateTime, RunId, RunStatus};
use serde::Serialize;
use tokio::{
    sync::broadcast::{Receiver, error::RecvError},
    time::{Instant, Interval, interval_at},
};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    Rmm,
    alerts::AlertView,
    devices::{AgentView, DevicePatchingView, DeviceView, RemoteUserView},
    jobs::{OutputPiece, RunCountsView, RunStatusView},
    live::SampleView,
    patching::UpdateProgressView,
};

/// What this component tells the streams, beside what the hub says of
/// devices.
#[derive(Debug, Clone)]
pub enum Event {
    Samples {
        device: DeviceId,
        company: CompanyId,
        samples: Arc<[SampleView]>,
    },
    /// One is new or changed.
    Alert(Arc<db::alerts::Alert>),
    /// Runs that changed.
    Runs(Arc<[db::jobs::Changed]>),
    /// How a job stands, in each company.
    Job {
        job: JobId,
        counts: Arc<[(CompanyId, RunStatus, i64)]>,
    },
    /// Devices that joined or left groups.
    Groups(Arc<[db::device_groups::Change]>),
    /// Hypervisors with other virtual machines, and devices that are on
    /// another hypervisor.
    Guests(Arc<[(DeviceId, CompanyId)]>),
    /// Devices whose updates stand otherwise.
    Patching(Arc<[(DeviceId, CompanyId, model::DevicePatching)]>),
    /// What a device does with its updates; `None` when nothing.
    Progress {
        device: DeviceId,
        company: CompanyId,
        progress: Option<UpdateProgressView>,
    },
    /// What a run printed.
    Output {
        run: RunId,
        company: CompanyId,
        pieces: Arc<[OutputPiece]>,
    },
}

/// How often the session behind a stream is looked at again: it ends with the
/// session, and follows what its user may see.
const RECHECK_EVERY: Duration = Duration::from_secs(60);

/// One message of the stream.
#[derive(Debug, Serialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DeviceStreamEvent {
    /// First, and after a gap: load again whatever is on screen.
    Reset,
    /// An agent came online or went offline.
    Status {
        device_id: Uuid,
        agent: AgentView,
        online: bool,
        /// When it was last seen.
        #[serde(with = "time::serde::rfc3339")]
        last_seen_at: OffsetDateTime,
    },
    /// A device is new or changed.
    Updated { device: Box<DeviceView> },
    /// A device was archived.
    Removed { device_id: Uuid },
    /// A remote desktop session with a device started or ended.
    RemoteSession {
        device_id: Uuid,
        /// Null when it ended.
        #[schema(required = true)]
        remote_user: Option<RemoteUserView>,
    },
    /// What a device you watch measured, oldest first. The first after
    /// watching are of the last two minutes, and may repeat some.
    Samples {
        device_id: Uuid,
        samples: Vec<SampleView>,
    },
    /// An alert opened, was acknowledged or closed.
    Alert { alert: Box<AlertView> },
    /// Runs changed. For more of them, load them.
    Runs { runs: Vec<RunChange> },
    /// How many of a job's runs on devices you may see have which status.
    /// Not told for every single change.
    JobCounts { job_id: Uuid, counts: RunCountsView },
    /// Devices joined or left these groups.
    GroupMembers { group_ids: Vec<Uuid> },
    /// The virtual machines on these devices changed, or which hypervisor
    /// these are on.
    Guests { device_ids: Vec<Uuid> },
    /// How devices stand with their updates. Which updates that is about is
    /// to be loaded.
    Patching { devices: Vec<PatchingChange> },
    /// What a device you watch does with its updates.
    UpdateProgress {
        device_id: Uuid,
        /// Null when it is done.
        #[schema(required = true)]
        progress: Option<UpdateProgressView>,
    },
    /// What a run you watch printed. Some of it may come again, or be left
    /// out until the run ends: go by the positions.
    RunOutput {
        run_id: Uuid,
        pieces: Vec<OutputPiece>,
    },
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PatchingChange {
    pub device_id: Uuid,
    pub patching: DevicePatchingView,
}

/// What became of a run.
#[derive(Debug, Serialize, ToSchema)]
pub struct RunChange {
    pub id: Uuid,
    pub job_id: Uuid,
    pub device_id: Uuid,
    pub status: RunStatusView,
    pub reason: String,
    #[schema(required = true)]
    pub exit_code: Option<i32>,
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub started_at: Option<OffsetDateTime>,
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub finished_at: Option<OffsetDateTime>,
}

impl From<&db::jobs::Changed> for RunChange {
    fn from(c: &db::jobs::Changed) -> Self {
        Self {
            id: c.run.run.as_uuid(),
            job_id: c.run.job.as_uuid(),
            device_id: c.run.device.as_uuid(),
            status: c.status.into(),
            reason: c.reason.clone(),
            exit_code: c.exit_code,
            started_at: c.started_at,
            finished_at: c.finished_at,
        }
    }
}

struct Watcher {
    rmm: Rmm,
    current: CurrentSession,
    access: CompanyAccess,
    devices: Receiver<DeviceEvent>,
    events: Receiver<Event>,
    recheck: Interval,
    started: bool,
}

impl Watcher {
    fn view(&self, event: DeviceEvent) -> Option<DeviceStreamEvent> {
        if !self.access.allows(event.company_id) {
            return None;
        }
        let device_id = event.device_id.as_uuid();
        Some(match event.change {
            DeviceChange::Status { agent, online, at } => DeviceStreamEvent::Status {
                device_id,
                agent: agent.into(),
                online,
                last_seen_at: at,
            },
            DeviceChange::Updated(device) => DeviceStreamEvent::Updated {
                device: Box::new(DeviceView::new((*device).clone(), &self.rmm.agents)),
            },
            DeviceChange::Removed => DeviceStreamEvent::Removed { device_id },
            DeviceChange::RemoteSession(user) => DeviceStreamEvent::RemoteSession {
                device_id,
                remote_user: user.map(Into::into),
            },
        })
    }

    fn view_own(&self, event: Event) -> Option<DeviceStreamEvent> {
        match event {
            Event::Samples {
                device,
                company,
                samples,
            } => (self.access.allows(company) && self.rmm.live.watches(device, self.current.0.id))
                .then(|| DeviceStreamEvent::Samples {
                    device_id: device.as_uuid(),
                    samples: samples.to_vec(),
                }),
            Event::Alert(alert) => {
                self.access
                    .allows(alert.company_id)
                    .then(|| DeviceStreamEvent::Alert {
                        alert: Box::new((*alert).clone().into()),
                    })
            }
            Event::Runs(changed) => {
                let runs: Vec<_> = changed
                    .iter()
                    .filter(|c| self.access.allows(c.run.company))
                    .map(RunChange::from)
                    .collect();
                (!runs.is_empty()).then_some(DeviceStreamEvent::Runs { runs })
            }
            Event::Job { job, counts } => {
                let mut mine = RunCountsView::default();
                for (_, status, n) in counts.iter().filter(|(c, ..)| self.access.allows(*c)) {
                    mine.add(*status, *n);
                }
                (mine != RunCountsView::default()).then(|| DeviceStreamEvent::JobCounts {
                    job_id: job.as_uuid(),
                    counts: mine,
                })
            }
            Event::Groups(changes) => {
                let groups: BTreeSet<Uuid> = changes
                    .iter()
                    .filter(|c| self.access.allows(c.company))
                    .map(|c| c.group.as_uuid())
                    .collect();
                (!groups.is_empty()).then(|| DeviceStreamEvent::GroupMembers {
                    group_ids: groups.into_iter().collect(),
                })
            }
            Event::Guests(changed) => {
                let device_ids: Vec<_> = changed
                    .iter()
                    .filter(|(_, company)| self.access.allows(*company))
                    .map(|(device, _)| device.as_uuid())
                    .collect();
                (!device_ids.is_empty()).then_some(DeviceStreamEvent::Guests { device_ids })
            }
            Event::Patching(changed) => {
                let devices: Vec<_> = changed
                    .iter()
                    .filter(|(_, company, _)| self.access.allows(*company))
                    .map(|(device, _, patching)| PatchingChange {
                        device_id: device.as_uuid(),
                        patching: (*patching).into(),
                    })
                    .collect();
                (!devices.is_empty()).then_some(DeviceStreamEvent::Patching { devices })
            }
            Event::Progress {
                device,
                company,
                progress,
            } => (self.access.allows(company) && self.rmm.live.watches(device, self.current.0.id))
                .then(|| DeviceStreamEvent::UpdateProgress {
                    device_id: device.as_uuid(),
                    progress,
                }),
            Event::Output {
                run,
                company,
                pieces,
            } => (self.access.allows(company) && self.rmm.watching.watches(run, self.current.0.id))
                .then(|| DeviceStreamEvent::RunOutput {
                    run_id: run.as_uuid(),
                    pieces: pieces.to_vec(),
                }),
        }
    }

    /// Whether the session is still good. Does not count as using it: an open
    /// tab must not keep its user signed in.
    async fn still_signed_in(&mut self) -> bool {
        let Ok(mut conn) = self.rmm.pool.acquire().await else {
            return false;
        };
        match db::sessions::recheck(&mut conn, self.current.0.id).await {
            Ok(Some(session)) => {
                self.access = session.access.companies;
                true
            }
            _ => false,
        }
    }

    async fn next(&mut self) -> Option<DeviceStreamEvent> {
        if !self.started {
            self.started = true;
            return Some(DeviceStreamEvent::Reset);
        }
        let agents = self.rmm.agents.clone();
        loop {
            tokio::select! {
                event = self.devices.recv() => match event {
                    Ok(event) => {
                        if let Some(view) = self.view(event) {
                            return Some(view);
                        }
                    }
                    Err(RecvError::Lagged(_)) => return Some(DeviceStreamEvent::Reset),
                    Err(RecvError::Closed) => return None,
                },
                event = self.events.recv() => match event {
                    Ok(event) => {
                        if let Some(view) = self.view_own(event) {
                            return Some(view);
                        }
                    }
                    Err(RecvError::Lagged(_)) => return Some(DeviceStreamEvent::Reset),
                    Err(RecvError::Closed) => return None,
                },
                _ = self.recheck.tick() => {
                    let before: Option<HashSet<_>> = ids(&self.access);
                    if !self.still_signed_in().await {
                        return None;
                    }
                    if ids(&self.access) != before {
                        return Some(DeviceStreamEvent::Reset);
                    }
                }
                () = agents.closing() => return None,
            }
        }
    }
}

fn ids(access: &CompanyAccess) -> Option<HashSet<model::CompanyId>> {
    match access {
        CompanyAccess::All => None,
        CompanyAccess::Only(ids) => Some(ids.iter().copied().collect()),
    }
}

/// Changes to the devices and alerts you may see, and what the devices you
/// watch measure, as Server-Sent Events. Ends when the
/// session does.
#[utoipa::path(
    get,
    path = "/rmm/events",
    tag = "rmm",
    operation_id = "deviceEvents",
    security(("session" = [])),
    responses(
        (status = OK, description = "The stream", body = DeviceStreamEvent,
            content_type = "text/event-stream"),
        (status = UNAUTHORIZED, description = "No valid session",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn stream(State(rmm): State<Rmm>, current: CurrentSession) -> ApiResult<Response> {
    current.authorize(Action::DeviceList, Resource::Instance)?;
    let watcher = Watcher {
        // Subscribed before the client is told to load: nothing falls between.
        devices: rmm.agents.subscribe(),
        events: rmm.events.subscribe(),
        access: current.access().companies.clone(),
        recheck: interval_at(Instant::now() + RECHECK_EVERY, RECHECK_EVERY),
        started: false,
        rmm,
        current,
    };
    let stream = stream::unfold(watcher, |mut watcher| async move {
        let event = watcher.next().await?;
        let event = sse::Event::default()
            .json_data(&event)
            .unwrap_or_else(|_| sse::Event::default().comment("unreadable"));
        Some((Ok::<_, Infallible>(event), watcher))
    });
    // A buffering proxy would hold events back.
    let unbuffered = [(
        HeaderName::from_static("x-accel-buffering"),
        HeaderValue::from_static("no"),
    )];
    Ok((
        unbuffered,
        Sse::new(stream).keep_alive(KeepAlive::default()),
    )
        .into_response())
}
