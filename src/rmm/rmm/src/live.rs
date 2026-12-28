// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Devices whose pages are open: their agents send samples as they take
//! them, and those go to the browsers that asked. Nothing of it is stored.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use axum::{extract::State, http::StatusCode};
use http::{
    ApiError, ApiResult, CurrentSession, Problem,
    agents::{DeviceChange, Peer},
    extract::{Json, Path},
};
use model::{AgentKind, DeviceId, SessionId};
use serde::{Deserialize, Serialize};
use tokio::{
    sync::broadcast::error::RecvError,
    time::{Instant, interval},
};
use utoipa::ToSchema;
use wire::{SAMPLE_EVERY, Sample, Stream};

use crate::{Rmm, devices::readable, events::Event, metrics::clean};

/// Without being asked again, a page is taken for closed after this long.
const LEASE: Duration = Duration::from_secs(30);
const SWEEP_EVERY: Duration = Duration::from_secs(5);

struct Viewer {
    until: Instant,
    fast: bool,
}

#[derive(Default)]
struct Watched {
    /// By session.
    viewers: HashMap<SessionId, Viewer>,
    /// What its agent was told last; 0: nothing.
    every: u32,
}

impl Watched {
    fn wanted(&self) -> u32 {
        if self.viewers.is_empty() {
            0
        } else if self.viewers.values().any(|v| v.fast) {
            1
        } else {
            u32::try_from(SAMPLE_EVERY.as_secs()).unwrap_or(5)
        }
    }
}

/// Who is looking at which device.
#[derive(Clone, Default)]
pub struct Live(Arc<Mutex<HashMap<DeviceId, Watched>>>);

impl Live {
    fn devices(&self) -> MutexGuard<'_, HashMap<DeviceId, Watched>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Notes that a session is looking. Returns what to tell the agent, if
    /// anything.
    fn watch(&self, device: DeviceId, session: SessionId, fast: bool, replay: bool) -> Option<u32> {
        let mut devices = self.devices();
        let watched = devices.entry(device).or_default();
        let until = Instant::now() + LEASE;
        watched.viewers.insert(session, Viewer { until, fast });
        let wanted = watched.wanted();
        let tell = replay || wanted != watched.every;
        watched.every = wanted;
        tell.then_some(wanted)
    }

    /// Whether this session is looking at the device.
    pub fn watches(&self, device: DeviceId, session: SessionId) -> bool {
        self.devices().get(&device).is_some_and(|w| {
            w.viewers
                .get(&session)
                .is_some_and(|v| v.until > Instant::now())
        })
    }

    fn is_watched(&self, device: DeviceId) -> bool {
        self.devices().contains_key(&device)
    }

    /// Forgets those who left. Returns what to tell which agents.
    fn sweep(&self) -> Vec<(DeviceId, u32)> {
        let now = Instant::now();
        let mut tell = Vec::new();
        self.devices().retain(|device, watched| {
            watched.viewers.retain(|_, v| v.until > now);
            let wanted = watched.wanted();
            if wanted != watched.every {
                watched.every = wanted;
                tell.push((*device, wanted));
            }
            wanted > 0
        });
        tell
    }

    fn all(&self) -> Vec<(DeviceId, u32)> {
        let devices = self.devices();
        devices.iter().map(|(d, w)| (*d, w.every)).collect()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct VolumeUseView {
    /// Mount point or drive letter.
    pub name: String,
    pub used: u64,
    pub total: u64,
}

/// What a device measured at one moment. Sizes are in bytes, rates in bytes
/// per second.
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct SampleView {
    /// Milliseconds since 1970.
    pub at: i64,
    pub cpu_percent: f64,
    pub memory_used: u64,
    pub memory_total: u64,
    pub swap_used: u64,
    pub swap_total: u64,
    pub sent: f64,
    pub received: f64,
    /// Empty in samples taken every second.
    pub volumes: Vec<VolumeUseView>,
}

fn view(peer: Peer, s: Sample) -> Option<SampleView> {
    let finite = |n: f64| if n.is_finite() { n } else { 0.0 };
    Some(SampleView {
        at: i64::try_from(peer.time(s.at_ms)?.unix_timestamp_nanos() / 1_000_000).ok()?,
        cpu_percent: finite(s.cpu_percent),
        memory_used: s.memory_used,
        memory_total: s.memory_total,
        swap_used: s.swap_used,
        swap_total: s.swap_total,
        sent: finite(s.sent),
        received: finite(s.received),
        volumes: s
            .volumes
            .into_iter()
            .map(|v| VolumeUseView {
                name: clean(&v.name),
                used: v.used,
                total: v.total,
            })
            .collect(),
    })
}

impl Rmm {
    fn stream(&self, device: DeviceId, interval_seconds: u32) {
        self.agents
            .say(device, AgentKind::Rmm, Stream { interval_seconds });
    }

    pub(crate) fn live_samples(&self, peer: Peer, samples: Vec<Sample>) {
        if !self.live.is_watched(peer.device) {
            self.stream(peer.device, 0);
            return;
        }
        let samples: Vec<_> = samples.into_iter().filter_map(|s| view(peer, s)).collect();
        if !samples.is_empty() {
            self.publish(Event::Samples {
                device: peer.device,
                company: peer.company,
                samples: samples.into(),
            });
        }
    }

    /// Ends streams nobody looks at any more, and has agents that come back
    /// go on with theirs.
    pub(crate) async fn keep_streams(self) {
        let mut sweep = interval(SWEEP_EVERY);
        let mut changes = self.agents.subscribe();
        loop {
            tokio::select! {
                _ = sweep.tick() => {
                    for (device, every) in self.live.sweep() {
                        self.stream(device, every);
                    }
                }
                change = changes.recv() => {
                    let back = match change {
                        Ok(e) => match e.change {
                            DeviceChange::Status { agent: AgentKind::Rmm, online: true, .. } => {
                                Some(e.device_id)
                            }
                            _ => continue,
                        },
                        Err(RecvError::Lagged(_)) => None,
                        Err(RecvError::Closed) => return,
                    };
                    for (device, every) in self.live.all() {
                        if back.is_none_or(|b| b == device) {
                            self.stream(device, every);
                        }
                    }
                }
            }
        }
    }
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct WatchDevice {
    /// Samples every second instead of every five, without the volumes.
    #[serde(default)]
    pub fast: bool,
    /// Also the samples of the last two minutes: for a page just opened.
    #[serde(default)]
    pub replay: bool,
}

/// Watch a device: for 30 seconds from now, its samples arrive on this
/// session's event stream as they are taken. A page that stays open repeats
/// this before that.
#[utoipa::path(
    post,
    path = "/rmm/devices/{id}/watch",
    tag = "rmm",
    operation_id = "watchDevice",
    params(("id" = String, Path, description = "Device id or short id")),
    request_body = WatchDevice,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = NO_CONTENT, description = "Watching"),
        (status = NOT_FOUND, description = "No such device",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn watch(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Path(id): Path<String>,
    Json(body): Json<WatchDevice>,
) -> ApiResult<StatusCode> {
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let device = readable(&mut conn, &current, &id).await?;
    let session = current.0.id;
    if let Some(every) = rmm.live.watch(device.id, session, body.fast, body.replay) {
        rmm.stream(device.id, every);
    }
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn an_agent_streams_while_somebody_looks() {
        let live = Live::default();
        let device = DeviceId::new();
        let (ada, sam) = (SessionId::new(), SessionId::new());
        assert_eq!(live.watch(device, ada, false, true), Some(5));
        // Asked again it goes on; another viewer gets the last two minutes.
        assert_eq!(live.watch(device, ada, false, false), None);
        assert_eq!(live.watch(device, sam, false, true), Some(5));
        assert_eq!(live.watch(device, sam, true, false), Some(1));
        assert!(live.watches(device, ada) && live.watches(device, sam));
        assert!(!live.watches(DeviceId::new(), ada));

        tokio::time::advance(Duration::from_secs(20)).await;
        assert_eq!(live.watch(device, ada, false, false), None);
        tokio::time::advance(Duration::from_secs(11)).await;
        assert!(!live.watches(device, sam));
        assert_eq!(live.sweep(), [(device, 5)]);
        tokio::time::advance(Duration::from_secs(20)).await;
        assert_eq!(live.sweep(), [(device, 0)]);
        assert!(!live.is_watched(device) && live.sweep().is_empty());
    }
}
