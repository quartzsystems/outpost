// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The stream of device changes the web app keeps its tables current with.

use std::{collections::HashSet, convert::Infallible, time::Duration};

use authz::{Action, Resource};
use axum::{
    extract::State,
    http::{HeaderName, HeaderValue},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
};
use futures_util::stream;
use http::{
    ApiResult, CurrentSession, Problem,
    agents::{DeviceChange, DeviceEvent},
};
use model::{CompanyAccess, OffsetDateTime};
use serde::Serialize;
use tokio::{
    sync::broadcast::{Receiver, error::RecvError},
    time::{Instant, Interval, interval_at},
};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    Rmm,
    devices::{AgentView, DeviceView},
};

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
}

struct Watcher {
    rmm: Rmm,
    current: CurrentSession,
    access: CompanyAccess,
    events: Receiver<DeviceEvent>,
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
        })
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
                event = self.events.recv() => match event {
                    Ok(event) => {
                        if let Some(view) = self.view(event) {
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

/// Changes to the devices you may see, as Server-Sent Events. Ends when the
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
        events: rmm.agents.subscribe(),
        access: current.access().companies.clone(),
        recheck: interval_at(Instant::now() + RECHECK_EVERY, RECHECK_EVERY),
        started: false,
        rmm,
        current,
    };
    let stream = stream::unfold(watcher, |mut watcher| async move {
        let event = watcher.next().await?;
        let event = Event::default()
            .json_data(&event)
            .unwrap_or_else(|_| Event::default().comment("unreadable"));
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
