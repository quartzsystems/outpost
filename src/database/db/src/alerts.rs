// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Alerts: opened and closed by devices, by the server for devices that are
//! away, and by hand.

use model::{
    AlertId, CheckId, CompanyId, DeviceId, OffsetDateTime, PolicyId, Severity, SiteId, UserId,
};
use sqlx::{PgConnection, PgExecutor};
use uuid::Uuid;

use crate::{Error, companies::patterns, devices::stored, metrics::new_alert_records};

/// Why an alert closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseReason {
    /// The check passed again.
    Passed,
    ByHand,
    /// The device's policy no longer has the check.
    CheckRemoved,
    DeviceArchived,
}

impl CloseReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::ByHand => "by_hand",
            Self::CheckRemoved => "check_removed",
            Self::DeviceArchived => "device_archived",
        }
    }
}

impl std::str::FromStr for CloseReason {
    type Err = model::ValidationError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        [
            Self::Passed,
            Self::ByHand,
            Self::CheckRemoved,
            Self::DeviceArchived,
        ]
        .into_iter()
        .find(|r| r.as_str() == s)
        .ok_or_else(|| model::ValidationError::new("close_reason", format!("unknown '{s}'")))
    }
}

/// An alert, with the names of what it is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alert {
    pub id: AlertId,
    pub device_id: DeviceId,
    pub device_short_id: i64,
    pub device_name: String,
    pub company_id: CompanyId,
    pub company_short_id: i64,
    pub company_name: String,
    pub site_id: SiteId,
    pub site_name: String,
    pub policy_id: PolicyId,
    pub policy_name: String,
    pub check_id: CheckId,
    pub check_name: String,
    pub severity: Severity,
    pub subject: String,
    pub message: String,
    pub opened_at: OffsetDateTime,
    pub acknowledged_at: Option<OffsetDateTime>,
    pub acknowledged_by: Option<String>,
    pub closed_at: Option<OffsetDateTime>,
    pub closed_by: Option<String>,
    pub close_reason: Option<CloseReason>,
}

/// Alerts with the names of what they are about, for a `where` clause and
/// what follows it.
macro_rules! alerts {
    ($ex:expr, $rest:literal $(, $arg:expr)* $(,)?) => {
        sqlx::query!(
            r#"select a.id, a.device_id, d.short_id as device_short_id,
                      d.friendly_name as device_name, a.company_id,
                      c.short_id as company_short_id, c.name as company_name, a.site_id,
                      s.name as site_name, a.policy_id, p.name as policy_name, a.check_id,
                      a.check_name, a.severity, a.subject, a.message, a.opened_at,
                      a.acknowledged_at, a.closed_at, a.close_reason,
                      btrim(ack.first_name || ' ' || ack.last_name) as acknowledged_by,
                      btrim(clo.first_name || ' ' || clo.last_name) as closed_by
               from rmm_alerts a
               join rmm_devices d on d.id = a.device_id
               join companies c on c.id = a.company_id
               join company_sites s on s.id = a.site_id
               join rmm_policies p on p.id = a.policy_id
               left join users ack on ack.id = a.acknowledged_by
               left join users clo on clo.id = a.closed_by "# + $rest
            $(, $arg)*
        )
        .fetch_all($ex)
        .await?
        .into_iter()
        .map(|r| {
            Ok(Alert {
                id: AlertId::from_uuid(r.id),
                device_id: DeviceId::from_uuid(r.device_id),
                device_short_id: r.device_short_id,
                device_name: r.device_name,
                company_id: CompanyId::from_uuid(r.company_id),
                company_short_id: r.company_short_id,
                company_name: r.company_name,
                site_id: SiteId::from_uuid(r.site_id),
                site_name: r.site_name,
                policy_id: PolicyId::from_uuid(r.policy_id),
                policy_name: r.policy_name,
                check_id: CheckId::from_uuid(r.check_id),
                check_name: r.check_name,
                severity: stored(&r.severity)?,
                subject: r.subject,
                message: r.message,
                opened_at: r.opened_at,
                acknowledged_at: r.acknowledged_at,
                acknowledged_by: r.acknowledged_by,
                closed_at: r.closed_at,
                closed_by: r.closed_by,
                close_reason: r.close_reason.as_deref().map(stored).transpose()?,
            })
        })
        .collect::<Result<Vec<Alert>, Error>>()
    };
}

fn uuids(ids: &[AlertId]) -> Vec<Uuid> {
    ids.iter().map(AlertId::as_uuid).collect()
}

pub async fn get_many<'e>(ex: impl PgExecutor<'e>, ids: &[AlertId]) -> Result<Vec<Alert>, Error> {
    alerts!(
        ex,
        "where a.id = any($1) order by a.opened_at, a.id",
        &uuids(ids)
    )
}

/// The column a list is sorted by. Ties go by when the alert opened, the
/// newest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sort {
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

impl Sort {
    fn as_str(self) -> &'static str {
        match self {
            Self::Severity => "severity",
            Self::Check => "check",
            Self::Message => "message",
            Self::Device => "device",
            Self::Company => "company",
            Self::Site => "site",
            Self::Opened => "opened",
            Self::AcknowledgedBy => "acknowledged_by",
            Self::Closed => "closed",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ListQuery<'a> {
    /// Only alerts of these companies; `None` for every company.
    pub only: Option<&'a [CompanyId]>,
    /// Open ones, or closed ones.
    pub open: bool,
    pub company: Option<CompanyId>,
    pub site: Option<SiteId>,
    pub device: Option<DeviceId>,
    pub severity: Option<Severity>,
    /// Words that must each appear in the check, message or device.
    pub search: &'a str,
    pub sort: Sort,
    pub descending: bool,
    pub offset: i64,
    pub limit: i64,
}

#[derive(Debug, Clone)]
pub struct ListPage {
    pub alerts: Vec<Alert>,
    /// How many match the search and severity.
    pub matching: i64,
    /// How many there are without them.
    pub total: i64,
}

pub async fn list(conn: &mut PgConnection, q: &ListQuery<'_>) -> Result<ListPage, Error> {
    let only: Option<Vec<Uuid>> = q.only.map(|o| o.iter().map(CompanyId::as_uuid).collect());
    let company = q.company.map(|c| c.as_uuid());
    let site = q.site.map(|s| s.as_uuid());
    let device = q.device.map(|d| d.as_uuid());
    let severity = q.severity.map(Severity::as_str);
    let words = patterns(q.search);
    let alerts = alerts!(
        &mut *conn,
        r#"cross join lateral (select case $8::text
                   when 'severity' then a.severity
                   when 'check' then lower(a.check_name)
                   when 'message' then lower(a.message)
                   when 'device' then lower(d.friendly_name)
                   when 'company' then lower(c.name)
                   when 'site' then lower(s.name)
                   when 'acknowledged_by' then lower(ack.first_name || ' ' || ack.last_name)
               end as word,
               case $8::text when 'opened' then a.opened_at
                             when 'closed' then a.closed_at end as moment) k
           where (a.closed_at is null) = $1
             and ($2::uuid[] is null or a.company_id = any($2))
             and ($3::uuid is null or a.company_id = $3)
             and ($4::uuid is null or a.site_id = $4)
             and ($5::uuid is null or a.device_id = $5)
             and ($6::text is null or a.severity = $6)
             and not exists (select 1 from unnest($7::text[]) w
                             where not (a.check_name ilike w or a.message ilike w
                                        or d.friendly_name ilike w or d.name ilike w))
           order by case when not $9 then k.word end asc nulls last,
                    case when $9 then k.word end desc nulls last,
                    case when not $9 then k.moment end asc nulls last,
                    case when $9 then k.moment end desc nulls last,
                    a.opened_at desc, a.id desc
           offset $10 limit $11"#,
        q.open,
        only.as_deref(),
        company,
        site,
        device,
        severity,
        &words,
        q.sort.as_str(),
        q.descending,
        q.offset,
        q.limit,
    )?;
    let counts = sqlx::query!(
        r#"select count(*) as "total!",
                  count(*) filter (where ($6::text is null or a.severity = $6)
                      and not exists (select 1 from unnest($7::text[]) w
                                      where not (a.check_name ilike w or a.message ilike w
                                                 or d.friendly_name ilike w or d.name ilike w)))
                      as "matching!"
           from rmm_alerts a join rmm_devices d on d.id = a.device_id
           where (a.closed_at is null) = $1
             and ($2::uuid[] is null or a.company_id = any($2))
             and ($3::uuid is null or a.company_id = $3)
             and ($4::uuid is null or a.site_id = $4)
             and ($5::uuid is null or a.device_id = $5)"#,
        q.open,
        only.as_deref(),
        company,
        site,
        device,
        severity,
        &words,
    )
    .fetch_one(&mut *conn)
    .await?;
    Ok(ListPage {
        alerts,
        matching: counts.matching,
        total: counts.total,
    })
}

/// What a device noticed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub sequence: i64,
    pub opened: bool,
    pub at: OffsetDateTime,
    pub policy_id: PolicyId,
    pub check_id: CheckId,
    pub subject: String,
    pub check_name: String,
    pub severity: Severity,
    pub message: String,
}

/// Applies what a device noticed, each event once; the alerts that changed.
/// `mail` holds the severities to send e-mail about. Call it in a
/// transaction.
pub async fn apply(
    conn: &mut PgConnection,
    device: DeviceId,
    queue_id: i64,
    events: &[Event],
    mail: &[Severity],
) -> Result<Vec<AlertId>, Error> {
    let sequences: Vec<i64> = events.iter().map(|e| e.sequence).collect();
    let new = new_alert_records(conn, device, queue_id, &sequences).await?;
    let mut changed = Vec::new();
    for (e, _) in events.iter().zip(new).filter(|(_, new)| *new) {
        let alert = if e.opened {
            open(conn, device, e, mail.contains(&e.severity)).await?
        } else {
            sqlx::query_scalar!(
                "update rmm_alerts set closed_at = greatest($4, opened_at), close_reason = 'passed'
                 where device_id = $1 and check_id = $2 and subject = $3 and closed_at is null
                 returning id",
                device.as_uuid(),
                e.check_id.as_uuid(),
                e.subject,
                e.at,
            )
            .fetch_optional(&mut *conn)
            .await?
        };
        changed.extend(alert.map(AlertId::from_uuid));
    }
    changed.sort_unstable();
    changed.dedup();
    // Opened and closed while the device was away: nobody needs to hurry.
    sqlx::query!(
        "update rmm_alerts set email_due_at = null where id = any($1) and closed_at is not null",
        &uuids(&changed)
    )
    .execute(conn)
    .await?;
    Ok(changed)
}

/// Opens an alert unless it is open. One of a check the device's policy no
/// longer has is over at once.
async fn open(
    conn: &mut PgConnection,
    device: DeviceId,
    e: &Event,
    mail: bool,
) -> Result<Option<Uuid>, Error> {
    Ok(sqlx::query_scalar!(
        r#"insert into rmm_alerts
             (id, device_id, company_id, site_id, policy_id, check_id, check_name, severity,
              subject, message, opened_at, closed_at, close_reason, email_due_at)
           select $1, d.id, d.company_id, d.site_id,
                  coalesce((select id from rmm_policies where id = $3), p.id),
                  $4, $5, $6, $7, $8, $9,
                  case when has.it then null else greatest(now(), $9) end,
                  case when has.it then null else 'check_removed' end,
                  case when has.it and $10 and (p.settings ->> 'email')::boolean then now() end
           from rmm_devices d
           join rmm_device_policies e on e.device_id = d.id
           join rmm_policies p on p.id = e.policy_id
           cross join lateral (select exists (
               select 1 from jsonb_array_elements(p.settings -> 'checks') c
               where (c ->> 'id')::uuid = $4 and (c ->> 'enabled')::boolean) as it) has
           where d.id = $2 and d.archived_at is null
           on conflict (device_id, check_id, subject) where closed_at is null do nothing
           returning id"#,
        Uuid::now_v7(),
        device.as_uuid(),
        e.policy_id.as_uuid(),
        e.check_id.as_uuid(),
        e.check_name,
        e.severity.as_str(),
        e.subject,
        e.message,
        e.at,
        mail,
    )
    .fetch_optional(conn)
    .await?)
}

/// Closes the open alerts of checks their devices' policies no longer have.
/// Call it in the transaction that changed a policy or which one applies.
pub async fn close_removed(conn: &mut PgConnection) -> Result<Vec<AlertId>, Error> {
    Ok(sqlx::query_scalar!(
        r#"update rmm_alerts a set closed_at = greatest(now(), a.opened_at),
                  close_reason = 'check_removed'
           from rmm_device_policies e
           join rmm_policies p on p.id = e.policy_id
           where a.closed_at is null and e.device_id = a.device_id
             and not exists (select 1 from jsonb_array_elements(p.settings -> 'checks') c
                             where (c ->> 'id')::uuid = a.check_id and (c ->> 'enabled')::boolean)
           returning a.id"#
    )
    .fetch_all(conn)
    .await?
    .into_iter()
    .map(AlertId::from_uuid)
    .collect())
}

/// Closes the open alerts of a device that is being archived.
pub async fn close_archived(
    conn: &mut PgConnection,
    device: DeviceId,
) -> Result<Vec<AlertId>, Error> {
    Ok(sqlx::query_scalar!(
        "update rmm_alerts set closed_at = greatest(now(), opened_at),
                close_reason = 'device_archived'
         where device_id = $1 and closed_at is null returning id",
        device.as_uuid()
    )
    .fetch_all(conn)
    .await?
    .into_iter()
    .map(AlertId::from_uuid)
    .collect())
}

/// Marks open alerts as seen; those it changed. Ones acknowledged before
/// keep who was first.
pub async fn acknowledge(
    conn: &mut PgConnection,
    ids: &[AlertId],
    by: UserId,
) -> Result<Vec<AlertId>, Error> {
    Ok(sqlx::query_scalar!(
        "update rmm_alerts set acknowledged_at = now(), acknowledged_by = $2
         where id = any($1) and closed_at is null and acknowledged_at is null returning id",
        &uuids(ids),
        by.as_uuid(),
    )
    .fetch_all(conn)
    .await?
    .into_iter()
    .map(AlertId::from_uuid)
    .collect())
}

/// Closes open alerts by hand; those it changed.
pub async fn close(
    conn: &mut PgConnection,
    ids: &[AlertId],
    by: UserId,
) -> Result<Vec<AlertId>, Error> {
    Ok(sqlx::query_scalar!(
        "update rmm_alerts set closed_at = greatest(now(), opened_at), closed_by = $2,
                close_reason = 'by_hand'
         where id = any($1) and closed_at is null returning id",
        &uuids(ids),
        by.as_uuid(),
    )
    .fetch_all(conn)
    .await?
    .into_iter()
    .map(AlertId::from_uuid)
    .collect())
}

// The Offline check.

/// A device that has been away for longer than a check of its policy allows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Away {
    pub device: DeviceId,
    pub check: CheckId,
}

/// Every such device without an alert for it since it was last seen. Nobody
/// was away before `since`, when the server started: it could not know. The
/// caller leaves out the devices that are connected.
pub async fn away<'e>(ex: impl PgExecutor<'e>, since: OffsetDateTime) -> Result<Vec<Away>, Error> {
    Ok(sqlx::query!(
        r#"select d.id, (c.it ->> 'id')::uuid as "check!"
           from rmm_policies p
           cross join lateral jsonb_array_elements(p.settings -> 'checks') as c (it)
           join rmm_device_policies e on e.policy_id = p.id
           join rmm_devices d on d.id = e.device_id
           join companies o on o.id = d.company_id
           where c.it ->> 'kind' = 'offline' and (c.it ->> 'enabled')::boolean
             and (c.it ->> 'devices' = 'all'
                  or c.it ->> 'devices' = replace(d.device_type, 'hypervisor', 'server') || 's')
             and d.archived_at is null and o.archived_at is null
             and greatest(d.rmm_last_seen_at, $1)
                 < now() - make_interval(mins => (c.it ->> 'minutes')::integer)
             and d.rmm_last_seen_at is not null
             and not exists (select 1 from rmm_alerts a
                             where a.device_id = d.id and a.check_id = (c.it ->> 'id')::uuid
                               and (a.closed_at is null or a.opened_at >= d.rmm_last_seen_at))"#,
        since,
    )
    .fetch_all(ex)
    .await?
    .into_iter()
    .map(|r| Away {
        device: DeviceId::from_uuid(r.id),
        check: CheckId::from_uuid(r.check),
    })
    .collect())
}

/// Opens an alert for each device that is away.
pub async fn open_away(
    conn: &mut PgConnection,
    away: &[Away],
    mail: &[Severity],
) -> Result<Vec<AlertId>, Error> {
    let ids: Vec<Uuid> = away.iter().map(|_| Uuid::now_v7()).collect();
    let devices: Vec<Uuid> = away.iter().map(|a| a.device.as_uuid()).collect();
    let checks: Vec<Uuid> = away.iter().map(|a| a.check.as_uuid()).collect();
    let mail: Vec<String> = mail.iter().map(|s| s.as_str().to_owned()).collect();
    Ok(sqlx::query_scalar!(
        r#"insert into rmm_alerts
             (id, device_id, company_id, site_id, policy_id, check_id, check_name, severity,
              message, is_offline, opened_at, email_due_at)
           select t.id, d.id, d.company_id, d.site_id, p.id, t.check_id, c.it ->> 'name',
                  c.it ->> 'severity',
                  'Not connected since ' ||
                      to_char(d.rmm_last_seen_at at time zone 'UTC', 'YYYY-MM-DD HH24:MI') || ' UTC',
                  true, now(),
                  case when (p.settings ->> 'email')::boolean and c.it ->> 'severity' = any($4)
                       then now() end
           from unnest($1::uuid[], $2::uuid[], $3::uuid[]) as t (id, device_id, check_id)
           join rmm_devices d on d.id = t.device_id
           join rmm_device_policies e on e.device_id = d.id
           join rmm_policies p on p.id = e.policy_id
           cross join lateral jsonb_array_elements(p.settings -> 'checks') as c (it)
           where (c.it ->> 'id')::uuid = t.check_id
           on conflict (device_id, check_id, subject) where closed_at is null do nothing
           returning id"#,
        &ids,
        &devices,
        &checks,
        &mail,
    )
    .fetch_all(conn)
    .await?
    .into_iter()
    .map(AlertId::from_uuid)
    .collect())
}

/// The open alerts of devices that were away.
pub async fn open_offline<'e>(ex: impl PgExecutor<'e>) -> Result<Vec<(AlertId, DeviceId)>, Error> {
    Ok(
        sqlx::query!("select id, device_id from rmm_alerts where closed_at is null and is_offline")
            .fetch_all(ex)
            .await?
            .into_iter()
            .map(|r| (AlertId::from_uuid(r.id), DeviceId::from_uuid(r.device_id)))
            .collect(),
    )
}

/// Closes alerts whose devices are back.
pub async fn close_passed<'e>(
    ex: impl PgExecutor<'e>,
    ids: &[AlertId],
) -> Result<Vec<AlertId>, Error> {
    Ok(sqlx::query_scalar!(
        "update rmm_alerts set closed_at = greatest(now(), opened_at), close_reason = 'passed'
         where id = any($1) and closed_at is null returning id",
        &uuids(ids)
    )
    .fetch_all(ex)
    .await?
    .into_iter()
    .map(AlertId::from_uuid)
    .collect())
}

// E-mail.

/// The alerts an e-mail is still to be sent about, oldest first, and since
/// when.
pub async fn email_due<'e>(
    ex: impl PgExecutor<'e>,
) -> Result<Vec<(AlertId, OffsetDateTime)>, Error> {
    Ok(sqlx::query!(
        r#"select id, email_due_at as "since!" from rmm_alerts
           where email_due_at is not null order by email_due_at, id"#
    )
    .fetch_all(ex)
    .await?
    .into_iter()
    .map(|r| (AlertId::from_uuid(r.id), r.since))
    .collect())
}

/// How many alert e-mails were sent in the last `window`.
pub async fn emails_since<'e>(
    ex: impl PgExecutor<'e>,
    window: std::time::Duration,
) -> Result<i64, Error> {
    Ok(sqlx::query_scalar!(
        r#"select count(*) as "count!" from rmm_alert_emails
           where sent_at > now() - make_interval(secs => $1)"#,
        window.as_secs_f64()
    )
    .fetch_one(ex)
    .await?)
}

/// Notes that one e-mail about these alerts was sent. With `counted` false
/// none was, and none will be.
pub async fn emailed(conn: &mut PgConnection, ids: &[AlertId], counted: bool) -> Result<(), Error> {
    sqlx::query!(
        "update rmm_alerts set email_due_at = null where id = any($1)",
        &uuids(ids)
    )
    .execute(&mut *conn)
    .await?;
    if counted {
        sqlx::query!(
            "insert into rmm_alert_emails (id) values ($1)",
            Uuid::now_v7()
        )
        .execute(&mut *conn)
        .await?;
        sqlx::query!("delete from rmm_alert_emails where sent_at < now() - interval '1 day'")
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use sqlx::PgPool;
    use time::Duration;

    use super::*;
    use crate::{
        enrollment::tests::{enroll, facts, site},
        policies,
    };

    const CPU: &str = "019b6500-0000-7000-8000-000000000001";
    const OFFLINE: &str = "019b6500-0000-7000-8000-000000000005";

    async fn event(conn: &mut PgConnection, sequence: i64, opened: bool, subject: &str) -> Event {
        let policy = policies::list(&mut *conn).await.unwrap().remove(0);
        Event {
            sequence,
            opened,
            at: OffsetDateTime::now_utc() - Duration::minutes(60 - sequence),
            policy_id: policy.id,
            check_id: CPU.parse().unwrap(),
            subject: subject.into(),
            check_name: "High CPU usage".into(),
            severity: Severity::Critical,
            message: "CPU was at 97%".into(),
        }
    }

    fn all(open: bool) -> ListQuery<'static> {
        ListQuery {
            only: None,
            open,
            company: None,
            site: None,
            device: None,
            severity: None,
            search: "",
            sort: Sort::Opened,
            descending: true,
            offset: 0,
            limit: 50,
        }
    }

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn events_count_once_and_one_alert_is_open_for_each_thing(pool: PgPool) {
        let conn: &mut PgConnection = &mut pool.acquire().await.unwrap();
        let (acme, hq) = site(conn, "Acme", "HQ").await;
        let device = enroll(conn, acme, hq, 1, &facts("a")).await;
        let events = [
            event(conn, 1, true, "C:").await,
            event(conn, 2, true, "D:").await,
            event(conn, 3, true, "C:").await,
        ];
        let mail = [Severity::Critical];
        let changed = apply(conn, device, 5, &events, &mail).await.unwrap();
        assert_eq!(changed.len(), 2);
        assert!(
            apply(conn, device, 5, &events, &mail)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(email_due(&mut *conn).await.unwrap().len(), 2);
        let d = crate::devices::get(&mut *conn, device).await.unwrap();
        assert_eq!(
            (d.open_alerts, d.worst_alert),
            (2, Some(Severity::Critical))
        );

        // Closed by hand, it stays closed until the device sees it pass and
        // fail again.
        let user = model::NewUser::new("a@example.com", "Ada", "", model::Role::Admin).unwrap();
        let user = crate::users::create(conn, &user, "h").await.unwrap();
        acknowledge(conn, &changed[..1], user.id).await.unwrap();
        assert_eq!(
            close(conn, &changed[..1], user.id).await.unwrap(),
            changed[..1]
        );
        let passed = [event(conn, 4, false, "C:").await];
        assert!(
            apply(conn, device, 5, &passed, &mail)
                .await
                .unwrap()
                .is_empty()
        );
        let page = list(conn, &all(false)).await.unwrap();
        assert_eq!((page.total, page.alerts.len()), (1, 1));
        let a = &page.alerts[0];
        assert_eq!(a.acknowledged_by.as_deref(), Some("Ada"));
        assert_eq!(a.close_reason, Some(CloseReason::ByHand));

        // Both at once, from a device that was away: no e-mail.
        let both = [
            event(conn, 5, true, "E:").await,
            event(conn, 6, false, "E:").await,
        ];
        let e = apply(conn, device, 5, &both, &mail).await.unwrap();
        assert_eq!(e.len(), 1);
        assert!(
            email_due(&mut *conn)
                .await
                .unwrap()
                .iter()
                .all(|(id, _)| *id != e[0])
        );
        let q = ListQuery {
            search: "97% a",
            severity: Some(Severity::Warning),
            ..all(true)
        };
        let page = list(conn, &q).await.unwrap();
        assert_eq!((page.matching, page.total), (0, 1));

        assert_eq!(close_archived(conn, device).await.unwrap().len(), 1);
        assert_eq!(list(conn, &all(true)).await.unwrap().total, 0);
    }

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn alerts_of_a_check_that_is_gone_close(pool: PgPool) {
        let conn: &mut PgConnection = &mut pool.acquire().await.unwrap();
        let (acme, hq) = site(conn, "Acme", "HQ").await;
        let device = enroll(conn, acme, hq, 1, &facts("a")).await;
        let first = [event(conn, 1, true, "").await];
        apply(conn, device, 5, &first, &[]).await.unwrap();
        assert!(close_removed(conn).await.unwrap().is_empty());
        assert!(email_due(&mut *conn).await.unwrap().is_empty());

        let default = policies::list(&mut *conn).await.unwrap().remove(0);
        let mut settings = default.content.endpoint().unwrap().clone();
        settings.checks[0].enabled = false;
        let input =
            model::PolicyInput::new("Default", "", model::PolicyContent::Endpoint(settings))
                .unwrap();
        policies::update(conn, default.id, &input).await.unwrap();
        assert_eq!(close_removed(conn).await.unwrap().len(), 1);

        // Sent before the device knew: kept, and over.
        let late = [event(conn, 2, true, "").await];
        let late = apply(conn, device, 5, &late, &[Severity::Critical])
            .await
            .unwrap();
        let late = get_many(&mut *conn, &late).await.unwrap().remove(0);
        assert_eq!(late.close_reason, Some(CloseReason::CheckRemoved));
    }

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn a_server_that_is_away_has_one_alert_until_it_was_back(pool: PgPool) {
        let conn: &mut PgConnection = &mut pool.acquire().await.unwrap();
        let (acme, hq) = site(conn, "Acme", "HQ").await;
        let device = enroll(conn, acme, hq, 1, &facts("a")).await;
        let last_seen = async |conn: &mut PgConnection, minutes: i32, kind: &str| {
            sqlx::query(
                "update rmm_devices set device_type = $1,
                        rmm_last_seen_at = now() - make_interval(mins => $2)",
            )
            .bind(kind)
            .bind(minutes)
            .execute(conn)
            .await
            .unwrap();
        };
        let long_ago = OffsetDateTime::now_utc() - Duration::DAY;
        assert!(
            away(&mut *conn, long_ago).await.unwrap().is_empty(),
            "never seen"
        );
        last_seen(conn, 6, "desktop").await;
        assert!(away(&mut *conn, long_ago).await.unwrap().is_empty());
        last_seen(conn, 4, "server").await;
        assert!(away(&mut *conn, long_ago).await.unwrap().is_empty());
        last_seen(conn, 6, "server").await;
        let now = OffsetDateTime::now_utc();
        assert!(
            away(&mut *conn, now).await.unwrap().is_empty(),
            "just started"
        );

        let gone = away(&mut *conn, long_ago).await.unwrap();
        let check: CheckId = OFFLINE.parse().unwrap();
        assert_eq!(gone, [Away { device, check }]);
        let ids = open_away(conn, &gone, &[Severity::Critical]).await.unwrap();
        assert_eq!(open_offline(&mut *conn).await.unwrap(), [(ids[0], device)]);
        assert_eq!(email_due(&mut *conn).await.unwrap()[0].0, ids[0]);
        assert!(away(&mut *conn, long_ago).await.unwrap().is_empty());
        // Closed while it is still away, it does not open again.
        close_passed(&mut *conn, &ids).await.unwrap();
        assert!(away(&mut *conn, long_ago).await.unwrap().is_empty());
        // It was back in between, and has gone again.
        sqlx::query("update rmm_alerts set opened_at = now() - interval '1 hour'")
            .execute(&mut *conn)
            .await
            .unwrap();
        assert_eq!(away(&mut *conn, long_ago).await.unwrap().len(), 1);
    }

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn sent_mail_is_counted(pool: PgPool) {
        let conn: &mut PgConnection = &mut pool.acquire().await.unwrap();
        let window = std::time::Duration::from_secs(600);
        emailed(conn, &[], true).await.unwrap();
        emailed(conn, &[], false).await.unwrap();
        assert_eq!(emails_since(&mut *conn, window).await.unwrap(), 1);
    }
}
