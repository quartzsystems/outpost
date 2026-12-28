// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Alerts: taking in what devices notice, noticing that they are away, and
//! what people do about it.

use std::{collections::BTreeSet, net::IpAddr, sync::Arc, time::Duration};

use authz::{Action, Resource};
use axum::extract::State;
use db::alerts::{Alert, CloseReason, Event};
use http::{
    ApiError, ApiResult, ClientIp, CurrentSession, Problem,
    agents::Peer,
    extract::{Json, Path, Query},
};
use model::{
    AgentKind, AlertId, CheckId, CompanyId, DeviceId, OffsetDateTime, PolicyId, Severity, SiteId,
};
use serde::{Deserialize, Serialize};
use tokio::time::{MissedTickBehavior, interval};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;
use wire::{Acknowledge, Queue, Records, alert_event, record};

use crate::{
    Rmm,
    devices::{DeviceSortOrder, authorize_in},
    metrics::{clean, clean_to},
    policies::SeverityView,
};

/// How often the server looks for devices that are away, or back.
const LOOK_EVERY: Duration = Duration::from_secs(10);

/// What a device noticed, if it makes sense.
fn event(peer: Peer, sequence: u64, e: &wire::AlertEvent) -> Option<Event> {
    let opened = match e.kind() {
        alert_event::Kind::Opened => true,
        alert_event::Kind::Closed => false,
        alert_event::Kind::Unspecified => return None,
    };
    let at = peer.time(e.at.checked_mul(1000)?)?;
    Some(Event {
        sequence: i64::try_from(sequence).ok()?,
        opened,
        at: at.min(OffsetDateTime::now_utc()),
        policy_id: PolicyId::from_uuid(e.policy_id.parse().ok()?),
        check_id: CheckId::from_uuid(e.check_id.parse().ok()?),
        subject: clean(&e.subject),
        check_name: clean(&e.name),
        severity: match e.severity() {
            wire::Severity::Critical => Severity::Critical,
            _ => Severity::Warning,
        },
        message: clean_to(&e.message, 1000),
    })
}

impl Rmm {
    /// Applies what a device noticed, then acknowledges it.
    pub(crate) async fn take_alerts(&self, peer: Peer, records: Records) -> Result<(), db::Error> {
        let Some(last) = records.records.last().map(|r| r.sequence) else {
            return Ok(());
        };
        let events: Vec<_> = records
            .records
            .iter()
            .filter_map(|r| match &r.body {
                Some(record::Body::Alert(e)) => event(peer, r.sequence, e),
                _ => None,
            })
            .collect();
        let mail = self.mailed_severities().await?;
        let mut tx = self.pool.begin().await?;
        let queue_id = records.queue_id.cast_signed();
        let changed = db::alerts::apply(&mut tx, peer.device, queue_id, &events, &mail).await?;
        tx.commit().await?;
        self.agents.say(
            peer.device,
            AgentKind::Rmm,
            Acknowledge {
                queue: Queue::Alerts.into(),
                queue_id: records.queue_id,
                sequence: last,
            },
        );
        self.tell_of_alerts(&changed).await
    }

    /// The severities that send e-mail: none while nobody is to get it.
    async fn mailed_severities(&self) -> Result<Vec<Severity>, db::Error> {
        let settings = db::settings::alerts(&self.pool).await?;
        Ok(if settings.recipients.is_empty() {
            Vec::new()
        } else {
            settings.severities
        })
    }

    /// Tells whoever is watching of alerts that changed, and of their
    /// devices, which show how many are open.
    pub(crate) async fn tell_of_alerts(&self, ids: &[AlertId]) -> Result<(), db::Error> {
        if ids.is_empty() {
            return Ok(());
        }
        self.mail_due.notify_one();
        let alerts = db::alerts::get_many(&self.pool, ids).await?;
        let devices: BTreeSet<DeviceId> = alerts.iter().map(|a| a.device_id).collect();
        for alert in alerts {
            self.publish(crate::events::Event::Alert(Arc::new(alert)));
        }
        self.devices_changed(&devices.into_iter().collect::<Vec<_>>())
            .await
    }

    /// The Offline check, the only one the server runs.
    pub(crate) async fn watch_offline(self) {
        // Nobody can have been away for longer than this server looks.
        let since = OffsetDateTime::now_utc();
        let mut look = interval(LOOK_EVERY);
        look.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            look.tick().await;
            if let Err(e) = self.look_for_offline(since, wire::PASS_FOR).await {
                tracing::warn!(error = %e, "looking for devices that are away failed");
            }
        }
    }

    /// Opens alerts for devices that have been away too long, counted from
    /// `since` at the earliest, and closes those of devices that have been
    /// `back` for long enough.
    pub async fn look_for_offline(
        &self,
        since: OffsetDateTime,
        back: Duration,
    ) -> Result<(), db::Error> {
        let mut away = db::alerts::away(&self.pool, since).await?;
        // Those that are connected were last seen when they connected.
        away.retain(|a| !self.agents.is_online(a.device, AgentKind::Rmm));
        let mut changed = Vec::new();
        if !away.is_empty() {
            let mail = self.mailed_severities().await?;
            let mut tx = self.pool.begin().await?;
            changed = db::alerts::open_away(&mut tx, &away, &mail).await?;
            tx.commit().await?;
        }
        let returned: Vec<AlertId> = db::alerts::open_offline(&self.pool)
            .await?
            .into_iter()
            .filter(|(_, device)| {
                self.agents
                    .online_for(*device, AgentKind::Rmm)
                    .is_some_and(|online| online >= back)
            })
            .map(|(alert, _)| alert)
            .collect();
        if !returned.is_empty() {
            changed.extend(db::alerts::close_passed(&self.pool, &returned).await?);
        }
        self.tell_of_alerts(&changed).await
    }
}

/// Why an alert closed: its check passed again, somebody closed it, the
/// device's policy no longer has the check, or the device was archived.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CloseReasonView {
    Passed,
    ByHand,
    CheckRemoved,
    DeviceArchived,
}

impl From<CloseReason> for CloseReasonView {
    fn from(reason: CloseReason) -> Self {
        match reason {
            CloseReason::Passed => Self::Passed,
            CloseReason::ByHand => Self::ByHand,
            CloseReason::CheckRemoved => Self::CheckRemoved,
            CloseReason::DeviceArchived => Self::DeviceArchived,
        }
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AlertDevice {
    pub id: Uuid,
    pub short_id: i64,
    /// Its friendly name.
    pub name: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AlertCompany {
    pub id: Uuid,
    pub short_id: i64,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AlertSite {
    pub id: Uuid,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AlertPolicy {
    pub id: Uuid,
    pub name: String,
}

/// Something that is, or was, wrong with a device.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AlertView {
    pub id: Uuid,
    /// The check's name when it failed.
    pub check: String,
    pub severity: SeverityView,
    /// The volume, where the check covers several; otherwise empty.
    pub subject: String,
    /// What is wrong, with the measured value.
    pub message: String,
    pub device: AlertDevice,
    /// Where the device was when it opened, as is the site.
    pub company: AlertCompany,
    pub site: AlertSite,
    /// The one that has the check.
    pub policy: AlertPolicy,
    #[serde(with = "time::serde::rfc3339")]
    pub opened_at: OffsetDateTime,
    #[schema(required = true)]
    #[serde(with = "time::serde::rfc3339::option")]
    pub acknowledged_at: Option<OffsetDateTime>,
    /// The person's name.
    #[schema(required = true)]
    pub acknowledged_by: Option<String>,
    /// Null while it is open.
    #[schema(required = true)]
    #[serde(with = "time::serde::rfc3339::option")]
    pub closed_at: Option<OffsetDateTime>,
    /// The person's name, if somebody closed it.
    #[schema(required = true)]
    pub closed_by: Option<String>,
    #[schema(required = true)]
    pub close_reason: Option<CloseReasonView>,
}

impl From<Alert> for AlertView {
    fn from(a: Alert) -> Self {
        Self {
            id: a.id.as_uuid(),
            check: a.check_name,
            severity: a.severity.into(),
            subject: a.subject,
            message: a.message,
            device: AlertDevice {
                id: a.device_id.as_uuid(),
                short_id: a.device_short_id,
                name: a.device_name,
            },
            company: AlertCompany {
                id: a.company_id.as_uuid(),
                short_id: a.company_short_id,
                name: a.company_name,
            },
            site: AlertSite {
                id: a.site_id.as_uuid(),
                name: a.site_name,
            },
            policy: AlertPolicy {
                id: a.policy_id.as_uuid(),
                name: a.policy_name,
            },
            opened_at: a.opened_at,
            acknowledged_at: a.acknowledged_at,
            acknowledged_by: a.acknowledged_by,
            closed_at: a.closed_at,
            closed_by: a.closed_by,
            close_reason: a.close_reason.map(Into::into),
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AlertPage {
    pub items: Vec<AlertView>,
    /// How many match the search and severity.
    pub matching: i64,
    /// How many there are without them.
    pub total: i64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AlertStatus {
    #[default]
    Open,
    Closed,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AlertSortBy {
    Severity,
    Check,
    Message,
    Device,
    Company,
    Site,
    #[default]
    Opened,
    AcknowledgedBy,
    Closed,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AlertListParams {
    /// Open alerts, or closed ones (default open).
    #[param(inline)]
    pub status: Option<AlertStatus>,
    pub company_id: Option<Uuid>,
    pub site_id: Option<Uuid>,
    pub device_id: Option<Uuid>,
    #[param(inline)]
    pub severity: Option<SeverityView>,
    /// Words that must each appear in the check, the message or the device's
    /// name.
    pub q: Option<String>,
    /// Sort column (default opened).
    #[param(inline)]
    pub sort: Option<AlertSortBy>,
    /// Sort order (default desc).
    #[param(inline)]
    pub order: Option<DeviceSortOrder>,
    /// How many to skip (default 0).
    pub offset: Option<u32>,
    /// Page size, 1 to 200 (default 50).
    pub limit: Option<u32>,
}

const DEFAULT_LIMIT: u32 = 50;
const MAX_LIMIT: u32 = 200;

/// List alerts across every company you can access, a page at a time.
#[utoipa::path(
    get,
    path = "/rmm/alerts",
    tag = "rmm",
    operation_id = "listAlerts",
    params(AlertListParams),
    security(("session" = [])),
    responses(
        (status = OK, description = "A page of alerts", body = AlertPage),
        (status = BAD_REQUEST, description = "Invalid parameters",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such company",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn list(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Query(params): Query<AlertListParams>,
) -> ApiResult<axum::Json<AlertPage>> {
    use db::alerts::Sort;

    current.authorize(Action::AlertList, Resource::Instance)?;
    let limit = params.limit.unwrap_or(DEFAULT_LIMIT);
    if !(1..=MAX_LIMIT).contains(&limit) {
        return Err(ApiError::bad_request(format!(
            "limit must be between 1 and {MAX_LIMIT}"
        )));
    }
    let company = params.company_id.map(CompanyId::from_uuid);
    if let Some(company) = company {
        authorize_in(&current, Action::AlertRead, company, || {
            ApiError::not_found("No such company.")
        })?;
    }
    // A site or device elsewhere simply has none.
    let only = current.companies();
    let search = params.q.unwrap_or_default();
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let page = db::alerts::list(
        &mut conn,
        &db::alerts::ListQuery {
            only: only.as_deref(),
            open: params.status.unwrap_or_default() == AlertStatus::Open,
            company,
            site: params.site_id.map(SiteId::from_uuid),
            device: params.device_id.map(DeviceId::from_uuid),
            severity: params.severity.map(Into::into),
            search: &search,
            sort: match params.sort.unwrap_or_default() {
                AlertSortBy::Severity => Sort::Severity,
                AlertSortBy::Check => Sort::Check,
                AlertSortBy::Message => Sort::Message,
                AlertSortBy::Device => Sort::Device,
                AlertSortBy::Company => Sort::Company,
                AlertSortBy::Site => Sort::Site,
                AlertSortBy::Opened => Sort::Opened,
                AlertSortBy::AcknowledgedBy => Sort::AcknowledgedBy,
                AlertSortBy::Closed => Sort::Closed,
            },
            descending: !matches!(params.order, Some(DeviceSortOrder::Asc)),
            offset: i64::from(params.offset.unwrap_or(0)),
            limit: i64::from(limit),
        },
    )
    .await?;
    Ok(axum::Json(AlertPage {
        items: page.alerts.into_iter().map(Into::into).collect(),
        matching: page.matching,
        total: page.total,
    }))
}

/// The most alerts one request changes.
const MAX_AT_ONCE: usize = 1000;

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AlertIds {
    /// 1 to 1000 alerts.
    pub ids: Vec<Uuid>,
}

fn no_such_alert() -> ApiError {
    ApiError::not_found("No such alert.")
}

#[derive(Clone, Copy)]
enum Deed {
    Acknowledge,
    Close,
}

/// Does it to all of these alerts, or to none if one is refused. Those that
/// are closed already, or acknowledged, stay as they are.
async fn act(
    rmm: &Rmm,
    current: &CurrentSession,
    ip: Option<IpAddr>,
    ids: Vec<Uuid>,
    deed: Deed,
) -> ApiResult<Vec<Alert>> {
    let mut ids: Vec<AlertId> = ids.into_iter().map(AlertId::from_uuid).collect();
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() || ids.len() > MAX_AT_ONCE {
        return Err(ApiError::validation(format!(
            "ids: must be 1 to {MAX_AT_ONCE}"
        )));
    }
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let alerts = db::alerts::get_many(&mut *tx, &ids).await?;
    if alerts.len() != ids.len() {
        return Err(no_such_alert());
    }
    for alert in &alerts {
        authorize_in(
            current,
            Action::AlertManage,
            alert.company_id,
            no_such_alert,
        )?;
    }
    let by = current.user().id;
    let (changed, action) = match deed {
        Deed::Acknowledge => (
            db::alerts::acknowledge(&mut tx, &ids, by).await?,
            "alert.acknowledge",
        ),
        Deed::Close => (db::alerts::close(&mut tx, &ids, by).await?, "alert.close"),
    };
    for alert in alerts.iter().filter(|a| changed.contains(&a.id)) {
        db::audit::record(
            &mut *tx,
            &db::audit::Entry {
                actor_id: Some(by),
                company_id: Some(alert.company_id),
                action,
                resource_type: "alert",
                resource_id: Some(alert.id.as_uuid()),
                ip,
                detail: serde_json::json!({
                    "check": alert.check_name,
                    "device": alert.device_name,
                    "message": alert.message,
                }),
            },
        )
        .await?;
    }
    let after = db::alerts::get_many(&mut *tx, &ids).await?;
    tx.commit().await.map_err(ApiError::internal)?;
    rmm.tell_of_alerts(&changed).await?;
    Ok(after)
}

/// Acknowledge many alerts: they stay open, marked as seen by you.
#[utoipa::path(
    post,
    path = "/rmm/alerts/acknowledge",
    tag = "rmm",
    operation_id = "acknowledgeAlerts",
    request_body = AlertIds,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "The alerts", body = [AlertView]),
        (status = FORBIDDEN, description = "Needs alerts.manage",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such alert",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "None, or too many",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn acknowledge(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Json(body): Json<AlertIds>,
) -> ApiResult<axum::Json<Vec<AlertView>>> {
    let alerts = act(&rmm, &current, ip, body.ids, Deed::Acknowledge).await?;
    Ok(axum::Json(alerts.into_iter().map(Into::into).collect()))
}

/// Close many alerts by hand. One whose check still fails opens again only
/// after the check has passed.
#[utoipa::path(
    post,
    path = "/rmm/alerts/close",
    tag = "rmm",
    operation_id = "closeAlerts",
    request_body = AlertIds,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "The alerts", body = [AlertView]),
        (status = FORBIDDEN, description = "Needs alerts.manage",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such alert",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "None, or too many",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn close(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Json(body): Json<AlertIds>,
) -> ApiResult<axum::Json<Vec<AlertView>>> {
    let alerts = act(&rmm, &current, ip, body.ids, Deed::Close).await?;
    Ok(axum::Json(alerts.into_iter().map(Into::into).collect()))
}

fn only(alerts: Vec<Alert>) -> ApiResult<axum::Json<AlertView>> {
    let alert = alerts.into_iter().next().ok_or_else(no_such_alert)?;
    Ok(axum::Json(alert.into()))
}

/// Acknowledge an alert: it stays open, marked as seen by you.
#[utoipa::path(
    post,
    path = "/rmm/alerts/{id}/acknowledge",
    tag = "rmm",
    operation_id = "acknowledgeAlert",
    params(("id" = Uuid, Path, description = "Alert id")),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "The alert", body = AlertView),
        (status = FORBIDDEN, description = "Needs alerts.manage",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such alert",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn acknowledge_one(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<Uuid>,
) -> ApiResult<axum::Json<AlertView>> {
    only(act(&rmm, &current, ip, vec![id], Deed::Acknowledge).await?)
}

/// Close an alert by hand. If its check still fails it opens again only after
/// the check has passed.
#[utoipa::path(
    post,
    path = "/rmm/alerts/{id}/close",
    tag = "rmm",
    operation_id = "closeAlert",
    params(("id" = Uuid, Path, description = "Alert id")),
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "The alert", body = AlertView),
        (status = FORBIDDEN, description = "Needs alerts.manage",
            body = Problem, content_type = "application/problem+json"),
        (status = NOT_FOUND, description = "No such alert",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn close_one(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Path(id): Path<Uuid>,
) -> ApiResult<axum::Json<AlertView>> {
    only(act(&rmm, &current, ip, vec![id], Deed::Close).await?)
}
