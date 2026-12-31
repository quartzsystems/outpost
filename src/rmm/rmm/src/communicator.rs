// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What the person at a device sees of Outpost: the icon of a Communicator
//! policy, and telling the devices.

use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use authz::{Action, Resource};
use axum::{
    body::Body,
    extract::State,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use db::{
    communicators::{Communicator, Said},
    policies::Affected,
};
use http::{
    ApiError, ApiResult, ClientIp, CurrentSession, Problem,
    agents::{DeviceChange, Peer},
    extract::Path,
};
use model::{AgentKind, DeviceId, PolicyId};
use signing::sha256;
use tokio::{
    sync::broadcast::error::RecvError,
    time::{Instant, sleep, timeout_at},
};
use wire::Message;

use crate::{
    Rmm, icons,
    policies::{PolicyView, entry, missing, resolve, view},
};

/// How long changes are gathered before the devices are told.
const GATHER: Duration = Duration::from_millis(200);
/// How often every connected device is looked at all the same: another server
/// may have changed something.
const LOOK_EVERY: Duration = Duration::from_secs(300);

fn no_icon() -> ApiError {
    ApiError::not_found("This policy has no icon of its own.")
}

/// A Communicator policy's own icon. The address from `icon_url` changes with
/// the icon, so the response may be cached for good.
#[utoipa::path(
    get,
    path = "/rmm/policies/{id}/icon",
    tag = "rmm",
    operation_id = "getPolicyIcon",
    params(("id" = String, Path, description = "Policy id or short id")),
    security(("session" = [])),
    responses(
        (status = OK, description = "The icon", content((Vec<u8> = "image/png"))),
        (status = NOT_FOUND, description = "No such policy, or it shows Outpost's icon",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn icon(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    current.authorize(Action::PolicyList, Resource::Instance)?;
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let id = resolve(&mut conn, &id).await?;
    let png = db::communicators::icon(&mut *conn, id)
        .await?
        .ok_or_else(no_icon)?;
    let headers = [
        (header::CONTENT_TYPE, "image/png"),
        (
            header::CACHE_CONTROL,
            "private, max-age=31536000, immutable",
        ),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; sandbox",
        ),
    ];
    Ok((
        headers.map(|(name, value)| (name, HeaderValue::from_static(value))),
        png,
    )
        .into_response())
}

/// Give a Communicator policy an icon of its own. The body is the picture
/// itself, a PNG or SVG of at most 256 KiB; what is kept is a PNG of 64 by 64
/// pixels drawn from it.
#[utoipa::path(
    put,
    path = "/rmm/policies/{id}/icon",
    tag = "rmm",
    operation_id = "setPolicyIcon",
    params(("id" = String, Path, description = "Policy id or short id")),
    request_body(
        description = "The picture",
        content((Vec<u8> = "image/png"), (Vec<u8> = "image/svg+xml"))
    ),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "The policy, with the new icon_url", body = PolicyView),
        (status = FORBIDDEN, description = "Needs policies.manage and access to all companies",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such policy",
            body = Problem, content_type = "application/problem+json"),
        (status = PAYLOAD_TOO_LARGE, description = "The picture is larger than 256 KiB",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY,
            description = "Not a PNG or SVG picture, or not a Communicator policy",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn set_icon(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<String>,
    body: Body,
) -> ApiResult<axum::Json<PolicyView>> {
    current.authorize(Action::PolicyManage, Resource::Instance)?;
    let file = axum::body::to_bytes(body, icons::MAX_UPLOAD_BYTES)
        .await
        .map_err(|_| {
            ApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "too_large",
                "The picture is larger than 256 KiB.",
            )
        })?;
    // One the library cannot take ends its own task and no other.
    let png = tokio::task::spawn_blocking(move || icons::draw(&file))
        .await
        .unwrap_or(Err("This picture could not be drawn."))
        .map_err(ApiError::validation)?;
    Ok(axum::Json(
        rmm.change_icon(&current, ip, &id, Some(&png)).await?,
    ))
}

/// Have a Communicator policy show Outpost's own icon again. Succeeds whether
/// or not it had another.
#[utoipa::path(
    delete,
    path = "/rmm/policies/{id}/icon",
    tag = "rmm",
    operation_id = "removePolicyIcon",
    params(("id" = String, Path, description = "Policy id or short id")),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "The policy", body = PolicyView),
        (status = FORBIDDEN, description = "Needs policies.manage and access to all companies",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such policy",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "It is not a Communicator policy",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn remove_icon(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<String>,
) -> ApiResult<axum::Json<PolicyView>> {
    current.authorize(Action::PolicyManage, Resource::Instance)?;
    Ok(axum::Json(rmm.change_icon(&current, ip, &id, None).await?))
}

/// What a device is told; an empty one if it is to show nothing.
fn to_wire(of: &Communicator, policies: &HashMap<PolicyId, Said>) -> wire::Communicator {
    let Some(said) = of.policy.and_then(|p| policies.get(&p)) else {
        return wire::Communicator::default();
    };
    let tray = &said.settings.tray;
    wire::Communicator {
        version: said.version.unsigned_abs(),
        tray: tray.show,
        name: tray.name_for(&of.company, of.device_name()),
        icon: said.icon.clone().unwrap_or_default(),
        about: tray.about,
        host_name: of.host_name.clone(),
        friendly_name: of.friendly_name.clone(),
        company: of.company.clone(),
        site: of.site.clone(),
        contact: match tray.contact {
            true => tray.contact_text.clone(),
            false => String::new(),
        },
        links: tray
            .links
            .iter()
            .map(|l| wire::TrayLink {
                label: l.label.clone(),
                url: l.url.clone(),
            })
            .collect(),
        session_status: tray.session_status,
    }
}

impl Rmm {
    async fn change_icon(
        &self,
        current: &CurrentSession,
        ip: Option<std::net::IpAddr>,
        id: &str,
        png: Option<&[u8]>,
    ) -> ApiResult<PolicyView> {
        let mut tx = self.pool.begin().await.map_err(ApiError::internal)?;
        let id = resolve(&mut tx, id).await?;
        let policy = db::policies::get_for_update(&mut tx, id)
            .await
            .map_err(missing)?;
        if policy.content.communicator().is_none() {
            return Err(ApiError::validation(
                "id: only a Communicator policy has an icon",
            ));
        }
        if !db::communicators::set_icon(&mut tx, id, png).await? {
            return view(&mut tx, id).await;
        }
        let affected = db::policies::affected(&mut *tx, Affected::Policy(id)).await?;
        let (action, detail) = match png {
            Some(_) => (
                "policy.icon_set",
                serde_json::json!({ "name": policy.name }),
            ),
            None => (
                "policy.icon_remove",
                serde_json::json!({ "name": policy.name }),
            ),
        };
        db::audit::record(&mut *tx, &entry(current, ip, action, id, detail)).await?;
        let view = view(&mut tx, id).await?;
        tx.commit().await.map_err(ApiError::internal)?;
        self.policies_changed(&affected, &[]).await?;
        Ok(view)
    }

    pub(crate) async fn communicator_state(
        &self,
        peer: Peer,
        state: &wire::CommunicatorState,
    ) -> Result<(), db::Error> {
        let problem = state.tray_problem.chars().filter(|c| !c.is_control());
        let problem: String = problem.take(200).collect();
        if db::communicators::set_tray_problem(&self.pool, peer.device, &problem).await? {
            self.updated(db::devices::get(&self.pool, peer.device).await?);
        }
        Ok(())
    }

    /// Keeps every connected device told of what it shows: once when it
    /// connects, and then only what has changed.
    pub(crate) async fn keep_communicators(self) {
        let mut changes = self.agents.subscribe();
        // What each connected device was told last, by its hash.
        let mut told: HashMap<DeviceId, [u8; 32]> = HashMap::new();
        let mut look = Instant::now();
        loop {
            // `None`: every one that is connected.
            let mut whose: Option<HashSet<DeviceId>> = Some(HashSet::new());
            let mut until = look;
            loop {
                let next = tokio::select! {
                    next = timeout_at(until, changes.recv()) => next,
                    () = self.names_changed.notified() => {
                        whose = None;
                        break;
                    }
                };
                let change = match next {
                    Ok(Ok(change)) => change,
                    Ok(Err(RecvError::Lagged(_))) => {
                        whose = None;
                        break;
                    }
                    Ok(Err(RecvError::Closed)) => return,
                    Err(_) => break,
                };
                match change.change {
                    DeviceChange::Status {
                        agent: AgentKind::Rmm,
                        online,
                        ..
                    } => {
                        // Another connection has been told nothing.
                        told.remove(&change.device_id);
                        if !online {
                            continue;
                        }
                    }
                    DeviceChange::Updated(_) => {}
                    _ => continue,
                }
                until = until.min(Instant::now() + GATHER);
                if let Some(whose) = &mut whose {
                    whose.insert(change.device_id);
                }
            }
            if Instant::now() >= look {
                whose = None;
            }
            if whose.is_none() {
                look = Instant::now() + LOOK_EVERY;
            }
            let online = |d: &DeviceId| self.agents.is_online(*d, AgentKind::Rmm);
            told.retain(|d, _| online(d));
            let devices: Vec<DeviceId> = match whose {
                Some(some) => some.into_iter().filter(|d| online(d)).collect(),
                None => {
                    let all = self.agents.online().into_iter();
                    all.filter(|(_, agent)| *agent == AgentKind::Rmm)
                        .map(|(device, _)| device)
                        .collect()
                }
            };
            if let Err(e) = self.tell_communicators(&devices, &mut told).await {
                tracing::error!(error = %e, "telling devices what they show failed");
                // They are all looked at again.
                look = Instant::now();
                sleep(Duration::from_secs(5)).await;
            }
        }
    }

    async fn tell_communicators(
        &self,
        devices: &[DeviceId],
        told: &mut HashMap<DeviceId, [u8; 32]>,
    ) -> Result<(), db::Error> {
        if devices.is_empty() {
            return Ok(());
        }
        let mut conn = self.pool.acquire().await?;
        let (of, policies) = db::communicators::of_devices(&mut conn, devices).await?;
        drop(conn);
        for of in of {
            let message = to_wire(&of, &policies);
            let hash = sha256(&message.encode_to_vec());
            if told.insert(of.device, hash) != Some(hash) {
                self.agents.say(of.device, AgentKind::Rmm, message);
            }
        }
        Ok(())
    }
}
