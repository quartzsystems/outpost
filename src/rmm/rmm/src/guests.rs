// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The virtual machines on hypervisors, and which device each of them is.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use authz::{Action, Resource};
use axum::extract::State;
use http::{ApiError, ApiResult, CurrentSession, Problem, agents::Peer, extract::Path};
use model::{AgentKind, DeviceId, Guest, LinkedDevice, OffsetDateTime, mac_address, uuid_key};
use serde::{Deserialize, Serialize};
use tokio::time::{Instant, sleep};
use utoipa::ToSchema;
use uuid::Uuid;
use wire::{GuestsPart, guest};

use crate::{
    Rmm,
    devices::{AgentState, readable, view_enum},
    events::Event,
    metrics::clean,
};

/// More than any hypervisor has; the rest is left out.
const MOST: usize = 5_000;
const MOST_ADAPTERS: usize = 100;
/// Parts that stopped coming are forgotten after this long.
const GIVE_UP: Duration = Duration::from_secs(5 * 60);
/// How often it is looked whether matches may have changed.
const LOOK_EVERY: Duration = Duration::from_secs(1);

struct Partial {
    next: u32,
    guests: Vec<wire::Guest>,
    since: Instant,
}

/// Lists of which not all parts are here yet.
#[derive(Clone, Default)]
pub struct Arriving(Arc<Mutex<HashMap<DeviceId, Partial>>>);

impl Arriving {
    /// Adds a part. Returns the whole once it is complete.
    fn add(&self, device: DeviceId, part: GuestsPart) -> Option<Vec<wire::Guest>> {
        let mut all = self.0.lock().unwrap_or_else(|p| p.into_inner());
        all.retain(|_, p| p.since.elapsed() < GIVE_UP);
        if part.index == 0 {
            let begun = Partial {
                next: 0,
                guests: Vec::new(),
                since: Instant::now(),
            };
            all.insert(device, begun);
        }
        let whole = all.get_mut(&device)?;
        if whole.next != part.index {
            all.remove(&device);
            return None;
        }
        whole.next += 1;
        let room = MOST.saturating_sub(whole.guests.len());
        whole.guests.extend(part.guests.into_iter().take(room));
        if part.last {
            all.remove(&device).map(|p| p.guests)
        } else {
            None
        }
    }
}

fn read(g: wire::Guest) -> Option<Guest> {
    let size = |bytes: u64| i64::try_from(bytes).unwrap_or(0);
    let id = clean(&g.id);
    let kind = match g.kind() {
        guest::Kind::Container => model::GuestKind::Container,
        guest::Kind::VirtualMachine | guest::Kind::Unspecified => model::GuestKind::VirtualMachine,
    };
    let state = match g.state() {
        guest::State::Running => model::GuestState::Running,
        guest::State::Stopped => model::GuestState::Stopped,
        guest::State::Paused => model::GuestState::Paused,
        guest::State::Saved => model::GuestState::Saved,
        guest::State::Other | guest::State::Unspecified => model::GuestState::Other,
    };
    let running = state == model::GuestState::Running;
    let uptime = g.uptime_seconds.and_then(|s| i64::try_from(s).ok());
    Some(Guest {
        kind,
        name: clean(&g.name),
        state,
        state_word: clean(&g.state_word),
        processors: i32::try_from(g.processors).unwrap_or(0),
        memory_bytes: size(g.memory_bytes),
        memory_used_bytes: g.memory_used_bytes.map(size),
        storage_bytes: size(g.storage_bytes),
        started_at: uptime
            .filter(|_| running)
            .and_then(|s| OffsetDateTime::now_utc().checked_sub(time::Duration::seconds(s))),
        os: clean(&g.os),
        uuid_key: uuid_key(&g.system_uuid),
        mac_addresses: g
            .mac_addresses
            .iter()
            .take(MOST_ADAPTERS)
            .filter_map(|a| mac_address(a))
            .collect(),
        id,
    })
    .filter(|g| !g.id.is_empty())
}

impl Rmm {
    pub(crate) async fn guests_part(&self, peer: Peer, part: GuestsPart) -> Result<(), db::Error> {
        let Some(whole) = self.guests_arriving.add(peer.device, part) else {
            return Ok(());
        };
        let guests: Vec<Guest> = whole.into_iter().filter_map(read).collect();
        let mut tx = self.pool.begin().await?;
        db::guests::replace(&mut tx, peer.device, &guests).await?;
        tx.commit().await?;
        self.publish(Event::Guests(Arc::new([(peer.device, peer.company)])));
        Ok(())
    }

    /// A device that is no hypervisor any more has no virtual machines.
    pub(crate) async fn no_hypervisor(&self, peer: Peer) -> Result<(), db::Error> {
        let mut tx = self.pool.begin().await?;
        let had_any = db::guests::forget(&mut tx, peer.device).await?;
        tx.commit().await?;
        if had_any {
            self.publish(Event::Guests(Arc::new([(peer.device, peer.company)])));
        }
        Ok(())
    }

    /// Keeps up which device each virtual machine is.
    pub(crate) async fn keep_matches(self) {
        loop {
            match self.refresh_matches().await {
                Ok(()) => sleep(LOOK_EVERY).await,
                Err(e) => {
                    tracing::error!(error = %e, "working out which devices virtual machines are failed");
                    sleep(LOOK_EVERY * 10).await;
                }
            }
        }
    }

    async fn refresh_matches(&self) -> Result<(), db::Error> {
        let mut tx = self.pool.begin().await?;
        if !db::guests::take_work(&mut *tx).await? {
            return Ok(());
        }
        let changed = db::guests::rematch(&mut tx).await?;
        tx.commit().await?;
        if !changed.is_empty() {
            self.publish(Event::Guests(changed.into()));
        }
        Ok(())
    }
}

view_enum!(GuestKindView from GuestKind { VirtualMachine, Container });
view_enum!(
    /// `other` is in the hypervisor's own word.
    GuestStateView from GuestState { Running, Stopped, Paused, Saved, Other }
);

/// The device that a virtual machine is.
#[derive(Debug, Serialize, ToSchema)]
pub struct GuestDevice {
    pub id: Uuid,
    pub short_id: i64,
    pub name: String,
    /// Its `outpost-agent`.
    pub agent: AgentState,
    pub open_alerts: i64,
}

/// A virtual machine on a hypervisor, as that described it.
#[derive(Debug, Serialize, ToSchema)]
pub struct GuestView {
    pub kind: GuestKindView,
    /// The hypervisor's own; unique together with the kind.
    pub id: String,
    pub name: String,
    pub state: GuestStateView,
    /// The hypervisor's word for `other`, else empty.
    pub state_word: String,
    pub processors: i32,
    /// 0 where the hypervisor does not tell, like the storage.
    pub memory_bytes: i64,
    /// Null where the hypervisor does not tell, and while it does not run.
    #[schema(required = true)]
    pub memory_used_bytes: Option<i64>,
    /// Of all its disks.
    pub storage_bytes: i64,
    /// Null while it does not run.
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    pub started_at: Option<OffsetDateTime>,
    /// Empty when the hypervisor does not know.
    pub os: String,
    /// The device it is, when Outpost knows and you may see that.
    #[schema(required = true)]
    pub device: Option<GuestDevice>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceGuests {
    pub items: Vec<GuestView>,
    /// When the hypervisor last said so; null until it has.
    #[schema(required = true)]
    #[serde(with = "time::serde::rfc3339::option")]
    pub reported_at: Option<OffsetDateTime>,
}

/// The virtual machines on a hypervisor, by name.
#[utoipa::path(
    get,
    path = "/rmm/devices/{id}/guests",
    tag = "rmm",
    operation_id = "getDeviceGuests",
    params(("id" = String, Path, description = "Device id or short id")),
    security(("session" = [])),
    responses(
        (status = OK, description = "The virtual machines; none on other devices",
            body = DeviceGuests),
        (status = NOT_FOUND, description = "No such device",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn list(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<axum::Json<DeviceGuests>> {
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let host = readable(&mut conn, &current, &id).await?;
    let (guests, reported_at) = db::guests::list(&mut conn, host.id).await?;
    let ids: Vec<DeviceId> = guests.iter().filter_map(|(_, device)| *device).collect();
    let mut devices: HashMap<DeviceId, GuestDevice> = db::devices::get_many(&mut *conn, &ids)
        .await?
        .into_iter()
        .filter(|d| may_see(&current, d.company_id))
        .map(|d| {
            let device = GuestDevice {
                id: d.id.as_uuid(),
                short_id: d.short_id,
                agent: AgentState::new(&d, AgentKind::Rmm, &rmm.agents),
                name: d.facts.host_name,
                open_alerts: d.open_alerts,
            };
            (d.id, device)
        })
        .collect();
    let items = guests
        .into_iter()
        .map(|(g, device)| GuestView {
            kind: g.kind.into(),
            id: g.id,
            name: g.name,
            state: g.state.into(),
            state_word: g.state_word,
            processors: g.processors,
            memory_bytes: g.memory_bytes,
            memory_used_bytes: g.memory_used_bytes,
            storage_bytes: g.storage_bytes,
            started_at: g.started_at,
            os: g.os,
            device: device.and_then(|id| devices.remove(&id)),
        })
        .collect();
    Ok(axum::Json(DeviceGuests { items, reported_at }))
}

fn may_see(current: &CurrentSession, company: model::CompanyId) -> bool {
    let resource = Resource::Company(company);
    current.authorize(Action::CompanyRead, resource).is_ok()
        && current.authorize(Action::DeviceRead, resource).is_ok()
}

/// The hypervisor that a device is a virtual machine on.
#[derive(Debug, Serialize, ToSchema)]
pub struct HypervisorView {
    pub id: Uuid,
    pub short_id: i64,
    pub name: String,
}

impl HypervisorView {
    /// `None` for one that the user may not see.
    pub fn visible(host: LinkedDevice, current: &CurrentSession) -> Option<Self> {
        may_see(current, host.company).then(|| Self {
            id: host.id.as_uuid(),
            short_id: host.short_id,
            name: host.name,
        })
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceHypervisor {
    /// Null when it is on none that Outpost knows and you may see.
    #[schema(required = true)]
    pub hypervisor: Option<HypervisorView>,
}

/// Which hypervisor a device is a virtual machine on.
#[utoipa::path(
    get,
    path = "/rmm/devices/{id}/hypervisor",
    tag = "rmm",
    operation_id = "getDeviceHypervisor",
    params(("id" = String, Path, description = "Device id or short id")),
    security(("session" = [])),
    responses(
        (status = OK, description = "The hypervisor, if there is one", body = DeviceHypervisor),
        (status = NOT_FOUND, description = "No such device",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn hypervisor(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<axum::Json<DeviceHypervisor>> {
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let device = readable(&mut conn, &current, &id).await?;
    let host = db::guests::host_of(&mut *conn, device.id).await?;
    Ok(axum::Json(DeviceHypervisor {
        hypervisor: host.and_then(|h| HypervisorView::visible(h, &current)),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(index: u32, last: bool, ids: &[&str]) -> GuestsPart {
        let guests = ids.iter().map(|id| wire::Guest {
            id: (*id).into(),
            ..wire::Guest::default()
        });
        GuestsPart {
            index,
            last,
            guests: guests.collect(),
        }
    }

    #[test]
    fn a_list_is_whole_only_with_every_part() {
        let arriving = Arriving::default();
        let device = DeviceId::new();
        assert!(arriving.add(device, part(1, true, &["9"])).is_none());
        assert!(arriving.add(device, part(0, false, &["1"])).is_none());
        // Another list begins.
        assert!(arriving.add(device, part(0, false, &["1"])).is_none());
        assert!(arriving.add(device, part(1, false, &["2"])).is_none());
        assert!(arriving.add(device, part(3, true, &["4"])).is_none());
        assert!(arriving.add(device, part(2, true, &["3"])).is_none());
        assert!(arriving.add(device, part(0, false, &["1"])).is_none());
        let whole = arriving.add(device, part(1, true, &["2"]));
        assert_eq!(whole.map(|w| w.len()), Some(2));
        assert_eq!(arriving.add(device, part(0, true, &[])), Some(Vec::new()));
    }

    #[test]
    fn what_a_hypervisor_says_is_made_storable() {
        let said = wire::Guest {
            id: "7\0".into(),
            state: guest::State::Stopped.into(),
            uptime_seconds: Some(5),
            memory_bytes: u64::MAX,
            system_uuid: "nonsense".into(),
            mac_addresses: vec!["00155D010203".into(), "x".into()],
            ..wire::Guest::default()
        };
        let read = read(said).map(|g| {
            let empty = g.started_at.is_none() && g.memory_bytes == 0 && g.uuid_key.is_empty();
            (g.id, g.mac_addresses, empty)
        });
        assert_eq!(
            read,
            Some(("7".into(), vec!["00:15:5d:01:02:03".into()], true))
        );
        assert!(super::read(wire::Guest::default()).is_none());
    }
}
