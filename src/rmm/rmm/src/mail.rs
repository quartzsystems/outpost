// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! E-mail about alerts: who gets it, and sending it, not too much at once.

use std::time::Duration;

use authz::{Action, Resource};
use axum::extract::State;
use db::alerts::Alert;
use http::{
    ApiError, ApiResult, ClientIp, CurrentSession, Problem,
    extract::Json,
    mailer::{self, Mail, SendError},
};
use model::{AlertId, AlertSettings, EmailSettings, OffsetDateTime, Severity};
use serde::{Deserialize, Serialize};
use tokio::time::{Instant, MissedTickBehavior, interval};
use utoipa::ToSchema;

use crate::{Rmm, policies::SeverityView};

/// No more than this many e-mails about alerts in [`WINDOW`].
const MOST: i64 = 20;
const WINDOW: Duration = Duration::from_secs(10 * 60);
/// How often to look for alerts that could not be mailed at once.
const LOOK_EVERY: Duration = Duration::from_secs(10);
/// How long to leave a mail server alone that failed: at first, and at most.
const PATIENCE: Duration = Duration::from_secs(15);
const MOST_PATIENCE: Duration = Duration::from_secs(10 * 60);
/// After this long nobody needs the e-mail any more.
const GIVE_UP: time::Duration = time::Duration::DAY;

/// Sends the e-mail that is due. Alerts themselves never wait for it.
pub struct Mailing {
    rmm: Rmm,
    /// There was too much; what waits becomes one summary.
    held: bool,
    /// The mail server failed: not before then, and how long to wait next.
    failing: Option<(Instant, Duration)>,
}

/// Where e-mail goes and what it links to.
struct Route {
    email: EmailSettings,
    recipients: Vec<String>,
    site: Option<String>,
}

impl Mailing {
    pub fn new(rmm: Rmm) -> Self {
        Self {
            rmm,
            held: false,
            failing: None,
        }
    }

    pub(crate) async fn run(mut self) {
        let due = self.rmm.mail_due.clone();
        let mut look = interval(LOOK_EVERY);
        look.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = look.tick() => {}
                () = due.notified() => {}
            }
            if let Err(e) = self.round().await {
                tracing::warn!(error = %e, "looking for e-mail to send failed");
            }
        }
    }

    /// Sends what is due and allowed now.
    pub async fn round(&mut self) -> Result<(), db::Error> {
        if self.failing.is_some_and(|(at, _)| Instant::now() < at) {
            return Ok(());
        }
        let pool = &self.rmm.pool;
        let due = db::alerts::email_due(pool).await?;
        if due.is_empty() {
            self.held = false;
            return Ok(());
        }
        let ids: Vec<AlertId> = due.iter().map(|(id, _)| *id).collect();
        let route = Route {
            email: db::settings::email(pool).await?,
            recipients: db::settings::alerts(pool).await?.recipients,
            site: db::settings::branding(pool).await?.site_url,
        };
        if !route.email.enabled || route.recipients.is_empty() {
            return self.done(&ids, false).await;
        }

        let mut room = MOST - db::alerts::emails_since(pool, WINDOW).await?;
        if room <= 0 {
            self.held = true;
            return Ok(());
        }
        let alerts = db::alerts::get_many(pool, &ids).await?;
        if self.held && alerts.len() > 1 {
            let (subject, body) = summary(&alerts, route.site.as_deref());
            if self.send(&route, &subject, &body).await {
                self.done(&ids, true).await?;
                self.held = false;
            } else {
                self.give_up_on_old(&due).await?;
            }
            return Ok(());
        }
        self.held = false;
        for alert in &alerts {
            // Over before anybody could be told.
            if alert.closed_at.is_some() {
                self.done(&[alert.id], false).await?;
                continue;
            }
            if room <= 0 {
                self.held = true;
                break;
            }
            let (subject, body) = message(alert, route.site.as_deref());
            if !self.send(&route, &subject, &body).await {
                return self.give_up_on_old(&due).await;
            }
            self.done(&[alert.id], true).await?;
            room -= 1;
        }
        Ok(())
    }

    /// Sends to each recipient by itself, so that an address the mail server
    /// refuses keeps nobody else from hearing. Whether anybody was reached.
    async fn send(&mut self, route: &Route, subject: &str, body: &str) -> bool {
        let mut reached = false;
        for to in &route.recipients {
            let mail = Mail {
                to,
                subject,
                body: body.to_owned(),
            };
            match mailer::send(&route.email, &self.rmm.key, mail).await {
                Ok(()) => reached = true,
                Err(e) => {
                    tracing::warn!(error = %e, "an e-mail about an alert was not sent");
                    // The others would only wait for the same.
                    if !reached && !matches!(e, SendError::Address(_) | SendError::Refused(_)) {
                        break;
                    }
                }
            }
        }
        self.failing = if reached {
            None
        } else {
            let wait = self.failing.map_or(PATIENCE, |(_, wait)| wait);
            Some((Instant::now() + wait, (wait * 2).min(MOST_PATIENCE)))
        };
        reached
    }

    async fn give_up_on_old(&self, due: &[(AlertId, OffsetDateTime)]) -> Result<(), db::Error> {
        let limit = OffsetDateTime::now_utc() - GIVE_UP;
        let old: Vec<AlertId> = due
            .iter()
            .filter(|(_, since)| *since < limit)
            .map(|(id, _)| *id)
            .collect();
        if old.is_empty() {
            return Ok(());
        }
        tracing::warn!(alerts = old.len(), "gave up sending e-mail about alerts");
        self.done(&old, false).await
    }

    async fn done(&self, ids: &[AlertId], sent: bool) -> Result<(), db::Error> {
        let mut tx = self.rmm.pool.begin().await?;
        db::alerts::emailed(&mut tx, ids, sent).await?;
        Ok(tx.commit().await?)
    }
}

fn word(severity: Severity) -> &'static str {
    match severity {
        Severity::Warning => "Warning",
        Severity::Critical => "Critical",
    }
}

/// "2026-03-04 05:06 UTC"
fn moment(at: OffsetDateTime) -> String {
    let at = at.to_offset(time::UtcOffset::UTC);
    format!("{} {:02}:{:02} UTC", at.date(), at.hour(), at.minute())
}

/// The subject and text about one alert.
fn message(a: &Alert, site: Option<&str>) -> (String, String) {
    let subject = format!(
        "{}: {} on {}",
        word(a.severity),
        a.check_name,
        a.device_name
    );
    let mut body = format!(
        "{}\n\nDevice: {}\nCompany: {}\nSite: {}\nCheck: {} ({})\nOpened: {}\n",
        a.message,
        a.device_name,
        a.company_name,
        a.site_name,
        a.check_name,
        word(a.severity),
        moment(a.opened_at),
    );
    if let Some(site) = site {
        body += &format!("\n{site}/devices/{}\n", a.device_short_id);
    }
    (subject, body)
}

/// The subject and text about all that opened while there was too much.
fn summary(alerts: &[Alert], site: Option<&str>) -> (String, String) {
    let n = alerts.len();
    let open = alerts.iter().filter(|a| a.closed_at.is_none()).count();
    let critical = alerts
        .iter()
        .filter(|a| a.severity == Severity::Critical)
        .count();
    let subject = format!("{n} more alerts opened");
    let mut body = format!(
        "{n} more alerts opened, {critical} of them critical. {open} are still open.\n\n\
         Outpost sends at most {MOST} e-mails about alerts in {} minutes, so these \
         come as one.\n",
        WINDOW.as_secs() / 60
    );
    if let Some(site) = site {
        body += &format!("\n{site}/alerts\n");
    }
    (subject, body)
}

/// Who hears of alerts by e-mail, and how long measurements are kept.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AlertSettingsView {
    /// Up to 50 e-mail addresses.
    pub recipients: Vec<String>,
    /// Alerts this bad send e-mail, unless their policy says otherwise.
    pub severities: Vec<SeverityView>,
    /// Measurements are kept for so many days, 1 to 365.
    pub history_days: u16,
}

impl From<AlertSettings> for AlertSettingsView {
    fn from(s: AlertSettings) -> Self {
        Self {
            recipients: s.recipients,
            severities: s.severities.into_iter().map(Into::into).collect(),
            history_days: s.history_days,
        }
    }
}

/// Who hears of alerts, and how long measurements are kept.
#[utoipa::path(
    get,
    path = "/rmm/alert-settings",
    tag = "rmm",
    operation_id = "getAlertSettings",
    security(("session" = [])),
    responses(
        (status = OK, description = "The alert settings", body = AlertSettingsView),
        (status = FORBIDDEN, description = "Cannot manage settings",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn settings(
    State(rmm): State<Rmm>,
    current: CurrentSession,
) -> ApiResult<axum::Json<AlertSettingsView>> {
    current.authorize(Action::SettingsRead, Resource::Instance)?;
    Ok(axum::Json(db::settings::alerts(&rmm.pool).await?.into()))
}

/// Change who hears of alerts, and how long measurements are kept. Older ones
/// are deleted soon after.
#[utoipa::path(
    put,
    path = "/rmm/alert-settings",
    tag = "rmm",
    operation_id = "updateAlertSettings",
    request_body = AlertSettingsView,
    security(("session" = [], "csrf" = [])),
    responses(
        (status = OK, description = "The settings as saved", body = AlertSettingsView),
        (status = FORBIDDEN, description = "Cannot manage settings",
            body = Problem, content_type = "application/problem+json"),
        (status = UNPROCESSABLE_ENTITY, description = "Invalid input",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn update_settings(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    current: CurrentSession,
    Json(body): Json<AlertSettingsView>,
) -> ApiResult<axum::Json<AlertSettingsView>> {
    current.authorize(Action::SettingsUpdate, Resource::Instance)?;
    let after = AlertSettings {
        recipients: body.recipients,
        severities: body.severities.into_iter().map(Into::into).collect(),
        history_days: body.history_days,
    }
    .normalize()?;
    let mut tx = rmm.pool.begin().await.map_err(ApiError::internal)?;
    let before = db::settings::alerts_for_update(&mut *tx).await?;
    if before == after {
        return Ok(axum::Json(after.into()));
    }
    db::settings::set_alerts(&mut *tx, &after).await?;
    db::audit::record(
        &mut *tx,
        &db::audit::Entry {
            actor_id: Some(current.user().id),
            company_id: None,
            action: "settings.update",
            resource_type: "settings",
            resource_id: None,
            ip,
            detail: serde_json::json!({ "key": "alerts", "from": before, "to": after }),
        },
    )
    .await?;
    tx.commit().await.map_err(ApiError::internal)?;
    if before.history_days != after.history_days {
        rmm.retention_changed.notify_one();
    }
    Ok(axum::Json(after.into()))
}
