// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Updates of devices' operating systems: which policy and exclusions apply
//! to a device, what it needs and has, and what was installed.

use std::collections::{BTreeMap, HashMap, HashSet};

use model::{
    CompanyId, DeviceId, DevicePatching, DeviceType, InstallId, OffsetDateTime, PolicyId, RunId,
    SiteId, UpdateId,
};
use patching::{Classification, State, Status};
use serde_json::Value;
use sqlx::{FromRow, PgConnection, PgExecutor, Postgres, QueryBuilder};
use uuid::Uuid;

use crate::{Error, companies::patterns};

/// Installs are kept this long.
const KEPT_DAYS: i32 = 366;

fn corrupt(e: impl std::fmt::Display) -> Error {
    Error::Corrupt(e.to_string())
}

fn uuids(only: Option<&[CompanyId]>) -> Option<Vec<Uuid>> {
    only.map(|o| o.iter().map(CompanyId::as_uuid).collect())
}

fn ids(devices: &[DeviceId]) -> Vec<Uuid> {
    devices.iter().map(DeviceId::as_uuid).collect()
}

fn status(text: &str) -> Result<Status, Error> {
    Status::parse(text).ok_or_else(|| corrupt(format!("status {text}")))
}

/// Held by whoever changes `rmm_device_updates`, until the transaction ends:
/// the totals of an update are shared by all devices that have it.
pub async fn lock(conn: &mut PgConnection) -> Result<(), Error> {
    sqlx::query!("select pg_advisory_xact_lock(hashtext('rmm_device_updates')::bigint) as locked")
        .fetch_one(conn)
        .await?;
    Ok(())
}

/// Takes the devices to which something else may apply since they were last
/// taken, up to `limit` notes of them.
pub async fn take_changed<'e>(ex: impl PgExecutor<'e>, limit: i64) -> Result<Vec<DeviceId>, Error> {
    let taken: HashSet<Uuid> = sqlx::query_scalar!(
        "delete from rmm_update_work where id in (
             select id from rmm_update_work order by id limit $1 for update skip locked)
         returning device_id",
        limit
    )
    .fetch_all(ex)
    .await?
    .into_iter()
    .collect();
    Ok(taken.into_iter().map(DeviceId::from_uuid).collect())
}

/// Works out anew which policy and exclusions apply to these devices, and
/// how their updates stand by them. Returns those for which that changed:
/// they are to be told. An archived device is forgotten, but for its history.
/// The caller holds [`lock`].
pub async fn settle(conn: &mut PgConnection, devices: &[DeviceId]) -> Result<Vec<DeviceId>, Error> {
    let devices = ids(devices);
    let gone: HashSet<Uuid> = sqlx::query_scalar!(
        "delete from rmm_device_updates u using rmm_devices d
         where u.device_id = any($1) and d.id = u.device_id and d.archived_at is not null
         returning u.device_id",
        &devices
    )
    .fetch_all(&mut *conn)
    .await?
    .into_iter()
    .collect();
    // Once enrolled again it is to send its list.
    sqlx::query!(
        "update rmm_device_patching h set report_sha256 = null from rmm_devices d
         where h.device_id = any($1) and d.id = h.device_id and d.archived_at is not null
           and h.report_sha256 is not null",
        &devices
    )
    .execute(&mut *conn)
    .await?;
    let changed: Vec<Uuid> = sqlx::query_scalar!(
        "with now as materialized (
             select d.id, p.id as policy_id, p.settings,
                    coalesce((select array_agg(distinct kb order by kb)
                              from rmm_update_exclusions x cross join unnest(x.kbs) kb
                              where x.id in (select e.exclusion_id from rmm_device_exclusions e
                                             where e.device_id = d.id)), '{}') as excluded
             from rmm_devices d
             join rmm_device_policies a on a.device_id = d.id
             left join rmm_policies p on p.id = a.update_policy_id
             where d.id = any($1) and d.archived_at is null)
         insert into rmm_device_patching as h (device_id, policy_id, settings, excluded, version)
         select id, policy_id, settings, excluded, nextval('rmm_policy_version_seq') from now
         on conflict (device_id) do update set
             policy_id = excluded.policy_id, settings = excluded.settings,
             excluded = excluded.excluded, version = excluded.version
         where (h.policy_id, h.settings, h.excluded)
                   is distinct from (excluded.policy_id, excluded.settings, excluded.excluded)
            or h.version = 0
         returning device_id",
        &devices
    )
    .fetch_all(&mut *conn)
    .await?;
    let counted: Vec<Uuid> = changed.iter().copied().chain(gone).collect();
    restate(conn, &counted).await?;
    Ok(changed.into_iter().map(DeviceId::from_uuid).collect())
}

/// Gives these devices' updates the status they have by what applies, and
/// counts them.
async fn restate(conn: &mut PgConnection, devices: &[Uuid]) -> Result<(), Error> {
    sqlx::query!(
        "with modes as materialized (
             select h.device_id, h.excluded,
                    coalesce((select jsonb_object_agg(r ->> 'classification', r ->> 'mode')
                              from jsonb_array_elements(h.settings -> 'rules') r), '{}') as modes
             from rmm_device_patching h where h.device_id = any($1)),
         now as (
             select u.device_id, u.update_id,
                    rmm_update_status(m.modes ->> w.classification, u.state,
                                      coalesce(w.kb = any(m.excluded), false),
                                      u.missing_since is not null) as status
             from modes m
             join rmm_device_updates u on u.device_id = m.device_id
             join rmm_updates w on w.id = u.update_id)
         update rmm_device_updates u set status = now.status, status_since = now()
         from now
         where u.device_id = now.device_id and u.update_id = now.update_id
           and u.status is distinct from now.status",
        devices
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "update rmm_device_patching h
         set installed = n.installed, pending = n.pending, missing = n.missing
         from (select d as device_id,
                      coalesce(sum(c.updates) filter (where c.status = 'installed'), 0)::integer
                          as installed,
                      coalesce(sum(c.updates) filter (where c.status = 'pending'), 0)::integer
                          as pending,
                      coalesce(sum(c.updates) filter (where c.status = 'missing'), 0)::integer
                          as missing
               from unnest($1::uuid[]) d
               left join rmm_device_update_counts c on c.device_id = d
               group by d) n
         where h.device_id = n.device_id
           and (h.installed, h.pending, h.missing)
               is distinct from (n.installed, n.pending, n.missing)",
        devices
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// What a device is to go by.
#[derive(Debug, Clone, PartialEq)]
pub struct Applies {
    pub device: DeviceId,
    pub version: i64,
    /// `patching::Settings`; `None` without an update policy.
    pub settings: Option<Value>,
    pub excluded: Vec<i32>,
}

/// What applies to those of these devices that take commands from `key` and
/// do not go by it yet; to all of them with `again`.
pub async fn to_send<'e>(
    ex: impl PgExecutor<'e>,
    key: &[u8],
    devices: &[DeviceId],
    again: bool,
) -> Result<Vec<Applies>, Error> {
    Ok(sqlx::query!(
        "select h.device_id, h.version, h.settings, h.excluded
         from rmm_device_patching h join rmm_devices d on d.id = h.device_id
         where h.device_id = any($1) and d.command_key = $2 and d.archived_at is null
           and h.version > 0 and ($3 or h.applied_version is distinct from h.version)",
        &ids(devices),
        key,
        again,
    )
    .fetch_all(ex)
    .await?
    .into_iter()
    .map(|r| Applies {
        device: DeviceId::from_uuid(r.device_id),
        version: r.version,
        settings: r.settings,
        excluded: r.excluded,
    })
    .collect())
}

/// Whether this is the list that is stored of a device.
pub async fn has_report<'e>(
    ex: impl PgExecutor<'e>,
    device: DeviceId,
    sha256: &[u8],
) -> Result<bool, Error> {
    Ok(sqlx::query_scalar!(
        "select 1 as one from rmm_device_patching where device_id = $1 and report_sha256 = $2",
        device.as_uuid(),
        sha256,
    )
    .fetch_optional(ex)
    .await?
    .is_some())
}

/// What is known of an update, wherever it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Details {
    pub update: Uuid,
    pub revision: i32,
    pub kb: Option<i32>,
    pub title: String,
    pub classification: Classification,
    pub severity: String,
    pub released_at: Option<OffsetDateTime>,
    pub size_bytes: i64,
    pub needs_restart: bool,
    pub support_url: String,
}

/// Everything a device needs and has.
#[derive(Debug, Clone)]
pub struct Report {
    pub device: DeviceId,
    pub sha256: Vec<u8>,
    pub updates: Vec<(Details, State)>,
}

async fn find(
    conn: &mut PgConnection,
    guids: &[Uuid],
    revisions: &[i32],
) -> Result<HashMap<(Uuid, i32), Uuid>, Error> {
    Ok(sqlx::query!(
        "select u.id, u.update_id, u.revision
         from unnest($1::uuid[], $2::integer[]) as n (update_id, revision)
         join rmm_updates u on u.update_id = n.update_id and u.revision = n.revision",
        guids,
        revisions,
    )
    .fetch_all(conn)
    .await?
    .into_iter()
    .map(|r| ((r.update_id, r.revision), r.id))
    .collect())
}

/// The rows of these updates, made where there are none. They come first of
/// all in a transaction, in one order, so that two do not wait for each
/// other.
async fn known(
    conn: &mut PgConnection,
    updates: &[&Details],
) -> Result<HashMap<(Uuid, i32), Uuid>, Error> {
    let distinct: BTreeMap<(Uuid, i32), &Details> = updates
        .iter()
        .map(|u| ((u.update, u.revision), *u))
        .collect();
    let guids: Vec<Uuid> = distinct.keys().map(|(id, _)| *id).collect();
    let revisions: Vec<i32> = distinct.keys().map(|(_, r)| *r).collect();
    let found = find(&mut *conn, &guids, &revisions).await?;
    if found.len() == distinct.len() {
        return Ok(found);
    }
    let new: Vec<&Details> = distinct
        .iter()
        .filter(|(key, _)| !found.contains_key(key))
        .map(|(_, u)| *u)
        .collect();
    sqlx::query!(
        "insert into rmm_updates (id, update_id, revision, kb, title, classification, severity,
                                  released_at, size_bytes, needs_restart, support_url)
         select * from unnest($1::uuid[], $2::uuid[], $3::integer[], $4::integer[], $5::text[],
                              $6::text[], $7::text[], $8::timestamptz[], $9::bigint[],
                              $10::boolean[], $11::text[])
         on conflict (update_id, revision) do nothing",
        &new.iter().map(|_| Uuid::now_v7()).collect::<Vec<_>>(),
        &new.iter().map(|u| u.update).collect::<Vec<_>>(),
        &new.iter().map(|u| u.revision).collect::<Vec<_>>(),
        &new.iter().map(|u| u.kb).collect::<Vec<_>>() as &[Option<i32>],
        &new.iter().map(|u| u.title.clone()).collect::<Vec<_>>(),
        &new.iter()
            .map(|u| u.classification.as_str().to_owned())
            .collect::<Vec<_>>(),
        &new.iter().map(|u| u.severity.clone()).collect::<Vec<_>>(),
        &new.iter().map(|u| u.released_at).collect::<Vec<_>>() as &[Option<OffsetDateTime>],
        &new.iter().map(|u| u.size_bytes).collect::<Vec<_>>(),
        &new.iter().map(|u| u.needs_restart).collect::<Vec<_>>(),
        &new.iter()
            .map(|u| u.support_url.clone())
            .collect::<Vec<_>>(),
    )
    .execute(&mut *conn)
    .await?;
    find(conn, &guids, &revisions).await
}

/// Replaces what is stored of these devices, each named once, and counts
/// again. Those that are archived are left out. The caller holds [`lock`].
pub async fn report(conn: &mut PgConnection, reports: &[Report]) -> Result<(), Error> {
    let named: Vec<&Details> = reports
        .iter()
        .flat_map(|r| r.updates.iter().map(|(u, _)| u))
        .collect();
    let known = known(&mut *conn, &named).await?;
    let devices: Vec<Uuid> = reports.iter().map(|r| r.device.as_uuid()).collect();
    let hashes: Vec<Vec<u8>> = reports.iter().map(|r| r.sha256.clone()).collect();
    // The ones that are not archived. One that is meanwhile is settled once
    // the lock is free, which takes away what is stored here.
    let devices_now: Vec<Uuid> = sqlx::query_scalar!(
        "select id from rmm_devices where id = any($1) and archived_at is null",
        &devices
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut rows: BTreeMap<(Uuid, Uuid), State> = BTreeMap::new();
    for r in reports {
        if !devices_now.contains(&r.device.as_uuid()) {
            continue;
        }
        for (u, state) in &r.updates {
            if let Some(id) = known.get(&(u.update, u.revision)) {
                rows.insert((r.device.as_uuid(), *id), *state);
            }
        }
    }
    let of: Vec<Uuid> = rows.keys().map(|(d, _)| *d).collect();
    let updates: Vec<Uuid> = rows.keys().map(|(_, u)| *u).collect();
    let states: Vec<String> = rows.values().map(|s| s.as_str().to_owned()).collect();
    sqlx::query!(
        "delete from rmm_device_updates u
         where u.device_id = any($1)
           and not exists (select 1 from unnest($2::uuid[], $3::uuid[]) as n (d, u)
                           where n.d = u.device_id and n.u = u.update_id)",
        &devices_now,
        &of,
        &updates,
    )
    .execute(&mut *conn)
    .await?;
    // Their status follows, counted with the rest.
    sqlx::query!(
        "insert into rmm_device_updates as u (device_id, update_id, state)
         select * from unnest($1::uuid[], $2::uuid[], $3::text[])
         on conflict (device_id, update_id) do update set
             state = excluded.state,
             missing_since = case when excluded.state = 'needed' then u.missing_since end
         where u.state <> excluded.state",
        &of,
        &updates,
        &states,
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "insert into rmm_device_patching (device_id, report_sha256)
         select n.device, n.sha256 from unnest($1::uuid[], $2::bytea[]) as n (device, sha256)
         where n.device = any($3)
         on conflict (device_id) do update set report_sha256 = excluded.report_sha256",
        &devices,
        &hashes,
        &devices_now,
    )
    .execute(&mut *conn)
    .await?;
    restate(conn, &devices_now).await
}

/// What a device says of itself, beside the updates.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Said {
    pub available: bool,
    /// Of the policy it goes by; 0 for none yet.
    pub version: i64,
    pub automation: bool,
    pub restored_at: Option<OffsetDateTime>,
    pub held: Vec<String>,
    pub settings_problem: String,
    pub assessed_at: Option<OffsetDateTime>,
    pub assessment_failed_at: Option<OffsetDateTime>,
    pub error_code: Option<i32>,
    pub error: String,
    pub restart_pending_since: Option<OffsetDateTime>,
    pub next_assessment_at: Option<OffsetDateTime>,
    pub next_download_at: Option<OffsetDateTime>,
    pub next_install_at: Option<OffsetDateTime>,
    pub next_feature_install_at: Option<OffsetDateTime>,
    pub next_restart_at: Option<OffsetDateTime>,
    /// By their maker's id: updates it should have by now, since when.
    pub missing: Vec<(Uuid, OffsetDateTime)>,
}

/// Stores what a device said. Whether anything changed. The caller holds
/// [`lock`].
pub async fn say(conn: &mut PgConnection, device: DeviceId, s: &Said) -> Result<bool, Error> {
    let known = sqlx::query_scalar!(
        "select 1 as one from rmm_devices where id = $1 and archived_at is null",
        device.as_uuid()
    )
    .fetch_optional(&mut *conn)
    .await?;
    if known.is_none() {
        return Ok(false);
    }
    let changed = sqlx::query!(
        "insert into rmm_device_patching as h
             (device_id, available, applied_version, automation, restored_at, held,
              settings_problem, assessed_at, assessment_failed_at, error_code, error,
              restart_pending_since, next_assessment_at, next_download_at, next_install_at,
              next_feature_install_at, next_restart_at)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17)
         on conflict (device_id) do update set
             available = excluded.available, applied_version = excluded.applied_version,
             automation = excluded.automation, restored_at = excluded.restored_at,
             held = excluded.held, settings_problem = excluded.settings_problem,
             assessed_at = excluded.assessed_at,
             assessment_failed_at = excluded.assessment_failed_at,
             error_code = excluded.error_code, error = excluded.error,
             restart_pending_since = excluded.restart_pending_since,
             next_assessment_at = excluded.next_assessment_at,
             next_download_at = excluded.next_download_at,
             next_install_at = excluded.next_install_at,
             next_feature_install_at = excluded.next_feature_install_at,
             next_restart_at = excluded.next_restart_at
         where (h.available, h.applied_version, h.automation, h.restored_at, h.held,
                h.settings_problem, h.assessed_at, h.assessment_failed_at, h.error_code, h.error,
                h.restart_pending_since, h.next_assessment_at, h.next_download_at,
                h.next_install_at, h.next_feature_install_at, h.next_restart_at)
               is distinct from
               (excluded.available, excluded.applied_version, excluded.automation,
                excluded.restored_at, excluded.held, excluded.settings_problem,
                excluded.assessed_at, excluded.assessment_failed_at, excluded.error_code,
                excluded.error, excluded.restart_pending_since, excluded.next_assessment_at,
                excluded.next_download_at, excluded.next_install_at,
                excluded.next_feature_install_at, excluded.next_restart_at)",
        device.as_uuid(),
        s.available,
        (s.version > 0).then_some(s.version),
        s.automation,
        s.restored_at,
        &s.held,
        s.settings_problem,
        s.assessed_at,
        s.assessment_failed_at,
        s.error_code,
        s.error,
        s.restart_pending_since,
        s.next_assessment_at,
        s.next_download_at,
        s.next_install_at,
        s.next_feature_install_at,
        s.next_restart_at,
    )
    .execute(&mut *conn)
    .await?
    .rows_affected()
        > 0;
    let missing: Vec<Uuid> = s.missing.iter().map(|(u, _)| *u).collect();
    let since: Vec<OffsetDateTime> = s.missing.iter().map(|(_, t)| *t).collect();
    let moved = sqlx::query!(
        "update rmm_device_updates u set missing_since = n.since
         from rmm_updates w
         left join unnest($2::uuid[], $3::timestamptz[]) as n (id, since) on n.id = w.update_id
         where u.device_id = $1 and w.id = u.update_id and u.state = 'needed'
           and u.missing_since is distinct from n.since",
        device.as_uuid(),
        &missing,
        &since,
    )
    .execute(&mut *conn)
    .await?
    .rows_affected()
        > 0;
    if moved {
        restate(conn, &[device.as_uuid()]).await?;
    }
    Ok(changed || moved)
}

/// What came of installing an update, as the device says.
#[derive(Debug, Clone)]
pub struct Install {
    pub id: InstallId,
    pub device: DeviceId,
    /// What asked for it; `None` for the policy.
    pub run: Option<RunId>,
    pub update: Details,
    pub started_at: OffsetDateTime,
    pub finished_at: OffsetDateTime,
    pub succeeded: bool,
    pub error_code: Option<i32>,
    pub error: String,
    pub restart_needed: bool,
}

/// Records installs, each once however often it is told. One whose run is
/// not this device's was not asked for by a person here. The caller holds
/// [`lock`].
pub async fn record(conn: &mut PgConnection, installs: &[Install]) -> Result<(), Error> {
    if installs.is_empty() {
        return Ok(());
    }
    let named: Vec<&Details> = installs.iter().map(|i| &i.update).collect();
    let known = known(&mut *conn, &named).await?;
    let of = |i: &Install| known.get(&(i.update.update, i.update.revision)).copied();
    // The list with the new states follows, or was here first.
    let devices = sqlx::query_scalar!(
        r#"with told as (
               select * from unnest($1::uuid[], $2::uuid[], $3::uuid[], $4::uuid[],
                                    $5::timestamptz[], $6::timestamptz[], $7::boolean[],
                                    $8::integer[], $9::text[], $10::boolean[])
                   as t (id, device_id, run_id, update_id, started_at, finished_at, succeeded,
                         error_code, error, restart_needed)),
           new as (
               insert into rmm_update_installs
                   (id, device_id, company_id, site_id, update_id, installed_by, user_id, run_id,
                    started_at, finished_at, result, error_code, error, restart_needed)
               select t.id, d.id, d.company_id, d.site_id, t.update_id,
                      case when t.run_id is null then 'policy' else 'manual' end,
                      j.started_by, r.id, t.started_at, t.finished_at,
                      case when t.succeeded then 'succeeded' else 'failed' end, t.error_code,
                      t.error, t.restart_needed
               from told t
               join rmm_devices d on d.id = t.device_id
               left join rmm_job_runs r on r.id = t.run_id and r.device_id = d.id
               left join rmm_jobs j on j.id = r.job_id
               where t.update_id is not null
               on conflict (id) do nothing
               returning *),
           last as (
               select distinct on (device_id, update_id) * from new
               order by device_id, update_id, finished_at desc, id desc),
           stands as (
               update rmm_device_updates u set
                   state = case when l.result = 'failed' or u.state <> 'needed' then u.state
                                when l.restart_needed then 'restart_needed' else 'installed' end,
                   installed_by = case when l.result = 'failed' then u.installed_by
                                       else l.installed_by end,
                   installer_id = case when l.result = 'failed' then u.installer_id
                                       else l.user_id end,
                   missing_since = case when l.result = 'failed' then u.missing_since end,
                   failed_at = case when l.result = 'failed' then l.finished_at end,
                   error_code = l.error_code,
                   error = l.error
               from last l
               where u.device_id = l.device_id and u.update_id = l.update_id
                 and (l.result = 'succeeded' or u.state = 'needed')
               returning u.device_id)
           select distinct device_id as "device_id!" from new"#,
        &installs.iter().map(|i| i.id.as_uuid()).collect::<Vec<_>>(),
        &installs
            .iter()
            .map(|i| i.device.as_uuid())
            .collect::<Vec<_>>(),
        &installs
            .iter()
            .map(|i| i.run.map(|r| r.as_uuid()))
            .collect::<Vec<_>>() as &[Option<Uuid>],
        &installs.iter().map(of).collect::<Vec<_>>() as &[Option<Uuid>],
        &installs.iter().map(|i| i.started_at).collect::<Vec<_>>(),
        &installs.iter().map(|i| i.finished_at).collect::<Vec<_>>(),
        &installs.iter().map(|i| i.succeeded).collect::<Vec<_>>(),
        &installs
            .iter()
            .map(|i| i.error_code.filter(|_| !i.succeeded))
            .collect::<Vec<_>>() as &[Option<i32>],
        &installs.iter().map(|i| i.error.clone()).collect::<Vec<_>>(),
        &installs
            .iter()
            .map(|i| i.restart_needed)
            .collect::<Vec<_>>(),
    )
    .fetch_all(&mut *conn)
    .await?;
    restate(conn, &devices).await
}

/// Removes installs older than a year; how many.
pub async fn remove_old<'e>(ex: impl PgExecutor<'e>) -> Result<u64, Error> {
    Ok(sqlx::query!(
        "delete from rmm_update_installs where finished_at < now() - make_interval(days => $1)",
        KEPT_DAYS
    )
    .execute(ex)
    .await?
    .rows_affected())
}

/// Which updates on which devices.
#[derive(Debug, Clone, Default)]
pub struct Filter<'a> {
    /// Only on devices of these companies; `None` for every company.
    pub only: Option<&'a [CompanyId]>,
    pub company: Option<CompanyId>,
    pub site: Option<SiteId>,
    pub device: Option<DeviceId>,
    pub device_type: Option<DeviceType>,
    /// Words that must each appear in the KB number, the title or, but for
    /// updates by themselves, the device's names.
    pub search: &'a str,
    /// Any of these; none for all.
    pub statuses: &'a [Status],
    pub classifications: &'a [Classification],
    pub severities: &'a [String],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    /// When its status became what it is.
    Since,
    Kb,
    Title,
    Device,
    Company,
    Site,
    Status,
    Classification,
    Severity,
    InstalledBy,
}

#[derive(Debug, Clone, Copy)]
pub struct Page {
    pub descending: bool,
    pub offset: i64,
    pub limit: i64,
}

type Query = QueryBuilder<Postgres>;

/// From the worst; what is not known last.
const SEVERITY: &str =
    "array_position(array['Critical', 'Important', 'Moderate', 'Low'], w.severity)";
/// In the order people see them.
const CLASSIFICATION: &str = "array_position(array['security_updates', 'critical_updates', \
    'updates', 'drivers', 'feature_packs', 'update_rollups', 'tools', 'feature_updates'], \
    w.classification)";
const STATUS: &str = "array_position(array['missing', 'pending', 'installed', 'not_deployed', \
    'excluded'], u.status)";

/// As constants, by which an index is found.
fn push_any(q: &mut Query, column: &str, values: impl Iterator<Item = &'static str>) {
    let values: Vec<String> = values.map(|v| format!("'{v}'")).collect();
    if !values.is_empty() {
        q.push(format!(" and {column} in ({})", values.join(", ")));
    }
}

fn push_update(q: &mut Query, f: &Filter<'_>) {
    push_any(
        q,
        "w.classification",
        f.classifications.iter().map(|c| c.as_str()),
    );
    if !f.severities.is_empty() {
        q.push(" and w.severity = any(")
            .push_bind(f.severities.to_vec())
            .push(")");
    }
}

/// Where the device (`d`) is.
fn push_place(q: &mut Query, f: &Filter<'_>) {
    if let Some(only) = uuids(f.only) {
        q.push(" and d.company_id = any(").push_bind(only).push(")");
    }
    if let Some(company) = f.company {
        q.push(" and d.company_id = ").push_bind(company.as_uuid());
    }
    if let Some(site) = f.site {
        q.push(" and d.site_id = ").push_bind(site.as_uuid());
    }
    if let Some(device) = f.device {
        q.push(" and d.id = ").push_bind(device.as_uuid());
    }
    if let Some(device_type) = f.device_type {
        q.push(" and (d.device_type = ")
            .push_bind(device_type.as_str());
        // They take the servers' policy.
        q.push(if device_type == DeviceType::Server {
            " or d.device_type = 'hypervisor')"
        } else {
            ")"
        });
    }
}

/// Each word in the update (`w`), for updates by themselves.
fn push_words(q: &mut Query, search: &str) {
    for word in patterns(search) {
        q.push(" and (w.title ilike ")
            .push_bind(word.clone())
            .push(" or 'KB' || w.kb ilike ")
            .push_bind(word)
            .push(")");
    }
}

/// Each word in the update or in the names of the device of `of`. It is
/// looked for in every update and device once, not in every pair of them.
fn push_words_of(q: &mut Query, search: &str, of: &str) {
    for word in patterns(search) {
        q.push(format!(
            " and ({of}.update_id in (select id from rmm_updates where title ilike "
        ))
        .push_bind(word.clone())
        .push(" or 'KB' || kb ilike ")
        .push_bind(word.clone())
        .push(format!(
            ") or {of}.device_id in (select id from rmm_devices where name ilike "
        ))
        .push_bind(word.clone())
        .push(" or friendly_name ilike ")
        .push_bind(word)
        .push("))");
    }
}

fn push_page(q: &mut Query, page: Page) {
    q.push(" offset ")
        .push_bind(page.offset)
        .push(" limit ")
        .push_bind(page.limit);
}

const fn direction(page: Page) -> &'static str {
    if page.descending {
        " desc nulls last"
    } else {
        " asc nulls last"
    }
}

/// An update on a device.
#[derive(Debug, Clone, FromRow)]
pub struct Row {
    pub device_id: Uuid,
    pub update_id: Uuid,
    pub kb: Option<i32>,
    pub title: String,
    pub classification: String,
    pub severity: String,
    pub released_at: Option<OffsetDateTime>,
    pub needs_restart: bool,
    pub support_url: String,
    pub state: String,
    pub status: String,
    pub status_since: OffsetDateTime,
    pub missing_since: Option<OffsetDateTime>,
    pub installed_by: Option<String>,
    pub installer: Option<String>,
    pub failed_at: Option<OffsetDateTime>,
    pub error_code: Option<i32>,
    pub error: String,
    /// The names of the exclusions that name it.
    pub excluded_by: Vec<String>,
    pub device_short_id: i64,
    pub device_name: String,
    pub device_friendly_name: String,
    pub company_id: Uuid,
    pub company_short_id: i64,
    pub company_name: String,
    pub site_name: String,
}

/// What an order of [`list`] needs to know beside the row itself.
#[derive(Clone, Copy, PartialEq, Eq)]
enum By {
    Row,
    Update,
    Device,
}

impl Sort {
    fn by(self) -> By {
        match self {
            Self::Since | Self::Status | Self::InstalledBy => By::Row,
            Self::Kb | Self::Title | Self::Classification | Self::Severity => By::Update,
            Self::Device | Self::Company | Self::Site => By::Device,
        }
    }
}

/// Which rows (`u`) are asked for, but for what `by` has seen to.
fn push_rows(q: &mut Query, f: &Filter<'_>, by: By) {
    q.push(" where u.status is not null");
    push_any(q, "u.status", f.statuses.iter().map(|s| s.as_str()));
    if by != By::Update && f.is_of_update() {
        q.push(" and u.update_id in (select w.id from rmm_updates w where true");
        push_update(q, f);
        q.push(")");
    }
    if by != By::Device && f.is_of_place() {
        q.push(" and u.device_id in (select d.id from rmm_devices d where true");
        push_place(q, f);
        q.push(")");
    }
    push_words_of(q, f.search, "u");
}

/// Which rows are on a page, in its order. Of a million rows only these are
/// joined with all that is shown of them, and the order needs as few of the
/// other tables as can be: those by a property of the update or of the device
/// go through these in order, and stop when the page is full.
fn push_keys(q: &mut Query, f: &Filter<'_>, sort: Sort, page: Page) {
    let by = sort.by();
    let direction = direction(page);
    q.push("select u.device_id, u.update_id from ");
    match by {
        By::Row => q.push("rmm_device_updates u"),
        By::Update => {
            q.push("(select w.id, ")
                .push(match sort {
                    Sort::Kb => "w.kb",
                    Sort::Classification => CLASSIFICATION,
                    Sort::Severity => SEVERITY,
                    _ => "lower(w.title)",
                })
                .push(" as key, lower(w.title) as title from rmm_updates w where true");
            push_update(q, f);
            q.push(" order by 2")
                .push(direction)
                .push(", 3, 1) w join rmm_device_updates u on u.update_id = w.id")
        }
        By::Device => {
            q.push("(select d.id, ")
                .push(match sort {
                    Sort::Company => "lower(c.name)",
                    Sort::Site => "lower(s.name)",
                    _ => "lower(d.name)",
                })
                .push(
                    " as key, lower(d.name) as name from rmm_devices d
                     join companies c on c.id = d.company_id
                     join company_sites s on s.id = d.site_id where true",
                );
            push_place(q, f);
            q.push(" order by 2")
                .push(direction)
                .push(", 3, 1) d join rmm_device_updates u on u.device_id = d.id")
        }
    };
    push_rows(q, f, by);
    q.push(" order by ");
    match by {
        // That column has no nulls; to say where they go would keep the index
        // of the open ones from being used.
        By::Row if sort == Sort::Since && page.descending => q.push("u.status_since desc"),
        By::Row if sort == Sort::Since => q.push("u.status_since"),
        By::Row => q
            .push(match sort {
                Sort::Status => STATUS,
                _ => "u.installed_by",
            })
            .push(direction)
            .push(", u.status_since desc"),
        By::Update => q.push("w.key").push(direction).push(", w.title, w.id"),
        By::Device => q.push("d.key").push(direction).push(", d.name, d.id"),
    };
    q.push(", u.device_id, u.update_id");
    push_page(q, page);
}

impl Filter<'_> {
    const fn is_of_update(&self) -> bool {
        !self.classifications.is_empty() || !self.severities.is_empty()
    }

    const fn is_of_place(&self) -> bool {
        self.only.is_some()
            || self.company.is_some()
            || self.site.is_some()
            || self.device.is_some()
            || self.device_type.is_some()
    }
}

/// Updates on devices, and how many there are.
pub async fn list(
    conn: &mut PgConnection,
    f: &Filter<'_>,
    sort: Sort,
    page: Page,
) -> Result<(Vec<Row>, i64), Error> {
    let mut q = Query::new("with k as materialized (select *, row_number() over () as n from (");
    push_keys(&mut q, f, sort, page);
    q.push(
        ") k)
         select u.device_id, u.update_id, w.kb, w.title, w.classification, w.severity,
                w.released_at, w.needs_restart, w.support_url, u.state, u.status, u.status_since,
                u.missing_since, u.installed_by,
                (select btrim(p.first_name || ' ' || p.last_name) from users p
                 where p.id = u.installer_id) as installer,
                u.failed_at, u.error_code, u.error,
                case when u.status = 'excluded' then
                    array(select distinct x.name from rmm_device_exclusions e
                          join rmm_update_exclusions x on x.id = e.exclusion_id
                          where e.device_id = u.device_id and w.kb = any(x.kbs) order by 1)
                else '{}' end as excluded_by,
                d.short_id as device_short_id, d.name as device_name,
                d.friendly_name as device_friendly_name, d.company_id,
                c.short_id as company_short_id, c.name as company_name, s.name as site_name
         from k
         join rmm_device_updates u on u.device_id = k.device_id and u.update_id = k.update_id
         join rmm_updates w on w.id = u.update_id
         join rmm_devices d on d.id = u.device_id
         join companies c on c.id = d.company_id
         join company_sites s on s.id = d.site_id
         order by k.n",
    );
    let rows: Vec<Row> = q.build_query_as().fetch_all(&mut *conn).await?;
    let matching = if f.search.trim().is_empty() {
        // Counted already.
        let mut q = Query::new(
            "select coalesce(sum(w.updates), 0)::bigint
             from rmm_device_update_counts w join rmm_devices d on d.id = w.device_id where true",
        );
        push_any(&mut q, "w.status", f.statuses.iter().map(|s| s.as_str()));
        push_update(&mut q, f);
        push_place(&mut q, f);
        q
    } else {
        let mut q = Query::new("select count(*) from rmm_device_updates u");
        push_rows(&mut q, f, By::Row);
        q
    }
    .build_query_scalar()
    .fetch_one(conn)
    .await?;
    Ok((rows, matching))
}

/// An update, and on how many devices it stands how.
#[derive(Debug, Clone, FromRow)]
pub struct Grouped {
    pub id: Uuid,
    pub kb: Option<i32>,
    pub title: String,
    pub classification: String,
    pub severity: String,
    pub released_at: Option<OffsetDateTime>,
    pub support_url: String,
    pub installed: i64,
    pub pending: i64,
    pub missing: i64,
    pub not_deployed: i64,
    pub excluded: i64,
    matching: i64,
}

/// The updates that stand in one of the statuses on some device, those
/// missing on the most first, and how many there are.
pub async fn grouped(
    conn: &mut PgConnection,
    f: &Filter<'_>,
    page: Page,
) -> Result<(Vec<Grouped>, i64), Error> {
    let mut q = Query::new("with n as (");
    if f.site.is_none() && f.device.is_none() && f.device_type.is_none() {
        // Counted already: for all, or for each company.
        q.push("select update_id, status, devices from rmm_update_totals where devices > 0");
        if f.only.is_none() && f.company.is_none() {
            q.push(" and company_id is null");
        } else {
            q.push(" and company_id is not null");
        }
        if let Some(only) = uuids(f.only) {
            q.push(" and company_id = any(").push_bind(only).push(")");
        }
        if let Some(company) = f.company {
            q.push(" and company_id = ").push_bind(company.as_uuid());
        }
    } else {
        q.push(
            "select u.update_id, u.status, count(*) as devices
             from rmm_device_updates u join rmm_devices d on d.id = u.device_id
             where u.status is not null",
        );
        push_place(&mut q, f);
        q.push(" group by 1, 2");
    }
    q.push(
        "), t as (
             select update_id,
                    coalesce(sum(devices) filter (where status = 'installed'), 0)::bigint
                        as installed,
                    coalesce(sum(devices) filter (where status = 'pending'), 0)::bigint as pending,
                    coalesce(sum(devices) filter (where status = 'missing'), 0)::bigint as missing,
                    coalesce(sum(devices) filter (where status = 'not_deployed'), 0)::bigint
                        as not_deployed,
                    coalesce(sum(devices) filter (where status = 'excluded'), 0)::bigint
                        as excluded
             from n group by 1)
         select w.id, w.kb, w.title, w.classification, w.severity, w.released_at, w.support_url,
                t.installed, t.pending, t.missing, t.not_deployed, t.excluded,
                count(*) over () as matching
         from t join rmm_updates w on w.id = t.update_id where true",
    );
    if !f.statuses.is_empty() {
        let some: Vec<&str> = f.statuses.iter().map(|s| s.as_str()).collect();
        q.push(format!(" and t.{} > 0", some.join(" + t.")));
    }
    push_update(&mut q, f);
    push_words(&mut q, f.search);
    q.push(" order by t.missing desc, t.pending desc, w.released_at desc nulls last, w.id");
    push_page(&mut q, page);
    let rows: Vec<Grouped> = q.build_query_as().fetch_all(conn).await?;
    let matching = rows.first().map_or(0, |r| r.matching);
    Ok((rows, matching))
}

#[derive(Debug, Clone, Default)]
pub struct HistoryFilter<'a> {
    pub on: Filter<'a>,
    pub from: Option<OffsetDateTime>,
    pub to: Option<OffsetDateTime>,
    pub succeeded: Option<bool>,
    /// By the policy, or by a person.
    pub by_policy: Option<bool>,
}

/// An install that ended.
#[derive(Debug, Clone, FromRow)]
pub struct HistoryRow {
    pub id: Uuid,
    pub update_id: Uuid,
    pub kb: Option<i32>,
    pub title: String,
    pub classification: String,
    pub severity: String,
    pub support_url: String,
    pub device_id: Uuid,
    pub device_short_id: i64,
    pub device_name: String,
    pub device_archived: bool,
    pub company_id: Uuid,
    pub company_short_id: i64,
    pub company_name: String,
    pub site_name: String,
    pub installed_by: String,
    pub installer: Option<String>,
    pub started_at: OffsetDateTime,
    pub finished_at: OffsetDateTime,
    pub result: String,
    pub error_code: Option<i32>,
    pub error: String,
    pub restart_needed: bool,
    /// The device has restarted since.
    pub restarted: bool,
    matching: i64,
}

/// What was installed, the newest first, and how much there is.
pub async fn history(
    conn: &mut PgConnection,
    f: &HistoryFilter<'_>,
    page: Page,
) -> Result<(Vec<HistoryRow>, i64), Error> {
    let mut q = Query::new(
        "select i.id, i.update_id, w.kb, w.title, w.classification, w.severity, w.support_url,
                i.device_id, d.short_id as device_short_id, d.name as device_name,
                d.archived_at is not null as device_archived, i.company_id,
                c.short_id as company_short_id, c.name as company_name, s.name as site_name,
                i.installed_by,
                (select btrim(p.first_name || ' ' || p.last_name) from users p
                 where p.id = i.user_id) as installer,
                i.started_at, i.finished_at, i.result, i.error_code, i.error, i.restart_needed,
                i.restart_needed and coalesce(d.last_restart_at > i.finished_at, false)
                    as restarted,
                count(*) over () as matching
         from rmm_update_installs i
         join rmm_updates w on w.id = i.update_id
         join rmm_devices d on d.id = i.device_id
         join companies c on c.id = i.company_id
         join company_sites s on s.id = i.site_id
         where true",
    );
    // Where the device was then.
    if let Some(only) = uuids(f.on.only) {
        q.push(" and i.company_id = any(").push_bind(only).push(")");
    }
    if let Some(company) = f.on.company {
        q.push(" and i.company_id = ").push_bind(company.as_uuid());
    }
    if let Some(site) = f.on.site {
        q.push(" and i.site_id = ").push_bind(site.as_uuid());
    }
    if let Some(device) = f.on.device {
        q.push(" and i.device_id = ").push_bind(device.as_uuid());
    }
    if let Some(from) = f.from {
        q.push(" and i.finished_at >= ").push_bind(from);
    }
    if let Some(to) = f.to {
        q.push(" and i.finished_at < ").push_bind(to);
    }
    if let Some(succeeded) = f.succeeded {
        q.push(if succeeded {
            " and i.result = 'succeeded'"
        } else {
            " and i.result = 'failed'"
        });
    }
    if let Some(policy) = f.by_policy {
        q.push(if policy {
            " and i.installed_by = 'policy'"
        } else {
            " and i.installed_by = 'manual'"
        });
    }
    push_update(&mut q, &f.on);
    push_words_of(&mut q, f.on.search, "i");
    q.push(" order by i.finished_at desc, i.id desc");
    push_page(&mut q, page);
    let rows: Vec<HistoryRow> = q.build_query_as().fetch_all(conn).await?;
    let matching = rows.first().map_or(0, |r| r.matching);
    Ok((rows, matching))
}

/// How these devices stand, in short; those that are archived are left out.
pub async fn standing<'e>(
    ex: impl PgExecutor<'e>,
    devices: &[DeviceId],
) -> Result<Vec<(DeviceId, CompanyId, DevicePatching)>, Error> {
    Ok(sqlx::query!(
        "select h.device_id, d.company_id, h.available, h.installed, h.pending, h.missing,
                h.restart_pending_since, h.assessed_at
         from rmm_device_patching h join rmm_devices d on d.id = h.device_id
         where h.device_id = any($1) and d.archived_at is null",
        &ids(devices)
    )
    .fetch_all(ex)
    .await?
    .into_iter()
    .map(|r| {
        let patching = DevicePatching {
            available: r.available,
            installed: r.installed,
            pending: r.pending,
            missing: r.missing,
            restart_pending_since: r.restart_pending_since,
            assessed_at: r.assessed_at,
        };
        (
            DeviceId::from_uuid(r.device_id),
            CompanyId::from_uuid(r.company_id),
            patching,
        )
    })
    .collect())
}

/// How one device stands, for its own page.
#[derive(Debug, Clone)]
pub struct Summary {
    /// `None` until the device said.
    pub said: Option<Said>,
    pub settings: Option<Value>,
    pub policy: Option<model::Named<PolicyId>>,
    pub version: i64,
    /// Of each status, how many updates.
    pub counts: HashMap<Status, i64>,
}

pub async fn summary(conn: &mut PgConnection, device: DeviceId) -> Result<Summary, Error> {
    let r = sqlx::query!(
        r#"select h.*, p.id as "p_id?", p.short_id as "p_short_id?", p.name as "p_name?"
           from rmm_device_patching h left join rmm_policies p on p.id = h.policy_id
           where h.device_id = $1"#,
        device.as_uuid()
    )
    .fetch_optional(&mut *conn)
    .await?;
    let mut counts = HashMap::new();
    for c in sqlx::query!(
        r#"select status, sum(updates)::bigint as "n!" from rmm_device_update_counts
           where device_id = $1 group by 1"#,
        device.as_uuid()
    )
    .fetch_all(conn)
    .await?
    {
        counts.insert(status(&c.status)?, c.n);
    }
    let Some(r) = r else {
        return Ok(Summary {
            said: None,
            settings: None,
            policy: None,
            version: 0,
            counts,
        });
    };
    Ok(Summary {
        said: r.available.map(|available| Said {
            available,
            version: r.applied_version.unwrap_or(0),
            automation: r.automation,
            restored_at: r.restored_at,
            held: r.held,
            settings_problem: r.settings_problem,
            assessed_at: r.assessed_at,
            assessment_failed_at: r.assessment_failed_at,
            error_code: r.error_code,
            error: r.error,
            restart_pending_since: r.restart_pending_since,
            next_assessment_at: r.next_assessment_at,
            next_download_at: r.next_download_at,
            next_install_at: r.next_install_at,
            next_feature_install_at: r.next_feature_install_at,
            next_restart_at: r.next_restart_at,
            missing: Vec::new(),
        }),
        settings: r.settings,
        policy: r
            .p_id
            .zip(r.p_short_id)
            .zip(r.p_name)
            .map(|((id, short_id), name)| model::Named {
                id: PolicyId::from_uuid(id),
                short_id,
                name,
            }),
        version: r.version,
        counts,
    })
}

/// Of these updates on devices, those that are still needed there, as their
/// maker names them: what a person may have installed. The oldest first.
pub async fn needed<'e>(
    ex: impl PgExecutor<'e>,
    chosen: &[(DeviceId, UpdateId)],
) -> Result<Vec<(DeviceId, (Uuid, i32))>, Error> {
    let devices: Vec<Uuid> = chosen.iter().map(|(d, _)| d.as_uuid()).collect();
    let updates: Vec<Uuid> = chosen.iter().map(|(_, u)| u.as_uuid()).collect();
    Ok(sqlx::query!(
        "select u.device_id, w.update_id, w.revision from rmm_device_updates u
         join rmm_updates w on w.id = u.update_id
         where u.state = 'needed'
           and (u.device_id, u.update_id) in (select * from unnest($1::uuid[], $2::uuid[]))
         order by u.device_id, w.released_at, w.id",
        &devices,
        &updates,
    )
    .fetch_all(ex)
    .await?
    .into_iter()
    .map(|r| (DeviceId::from_uuid(r.device_id), (r.update_id, r.revision)))
    .collect())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use model::{
        DeviceGroupId, DeviceGroupInput, ExclusionId, ExclusionInput, ExclusionTargetInput,
        GroupScope, NewUser, PackageId, PackageInput, PolicyContent, PolicyInput, Role, UserId,
    };
    use patching::{Mode, Settings};
    use sqlx::PgPool;

    use super::*;
    use crate::enrollment::tests::{enroll, facts, second_site, site};

    struct Bed {
        user: UserId,
        company: CompanyId,
        sites: [SiteId; 2],
        /// Two at the first site, one at the second.
        devices: Vec<DeviceId>,
        settings: Settings,
    }

    /// Three desktops whose update policy deploys updates, assesses drivers
    /// and does not deploy tools.
    async fn bed(conn: &mut PgConnection) -> Bed {
        let user = NewUser::new("ann@example.com", "Ann", "Lee", Role::Admin).unwrap();
        let user = crate::users::create(conn, &user, "hash").await.unwrap().id;
        let (company, hq) = site(conn, "Acme", "HQ").await;
        let branch = second_site(conn, company, "Branch").await;
        let mut devices = Vec::new();
        for (n, at) in [(1, hq), (2, hq), (3, branch)] {
            let mut facts = facts(&format!("pc-{n}"));
            facts.device_type = DeviceType::Desktop;
            devices.push(enroll(conn, company, at, n, &facts).await);
        }
        let mut settings = Settings::new(false);
        settings.automation = true;
        settings.rules[6].mode = Mode::DoNotDeploy;
        let content = PolicyContent::DesktopUpdates(settings.clone());
        let policy = PolicyInput::new("Desktops", "", content).unwrap();
        let policy = crate::policies::create(conn, &policy).await.unwrap().id;
        let package = PackageInput {
            desktop_updates: Some(policy),
            ..PackageInput::new("Full", "").unwrap()
        };
        let id = PackageId::new();
        crate::packages::save(conn, id, &package).await.unwrap();
        crate::packages::set_default(conn, id).await.unwrap();
        Bed {
            user,
            company,
            sites: [hq, branch],
            devices,
            settings,
        }
    }

    /// Works off what changed; the devices for which something else applies.
    async fn work(conn: &mut PgConnection) -> Vec<DeviceId> {
        let taken = take_changed(&mut *conn, 1000).await.unwrap();
        let mut changed = settle(conn, &taken).await.unwrap();
        changed.sort_unstable();
        changed
    }

    fn update(n: i32, classification: Classification) -> Details {
        Details {
            update: Uuid::from_u128(n.unsigned_abs().into()),
            revision: 1,
            kb: Some(5_000_000 + n),
            title: format!("Update {n}"),
            classification,
            severity: if n % 2 == 0 { "Critical" } else { "" }.into(),
            released_at: None,
            size_bytes: 1,
            needs_restart: false,
            support_url: String::new(),
        }
    }

    fn of(device: DeviceId, updates: Vec<(Details, State)>) -> Report {
        Report {
            device,
            sha256: vec![1; 32],
            updates,
        }
    }

    async fn statuses(conn: &mut PgConnection, device: DeviceId) -> Vec<(i32, Status)> {
        let f = Filter {
            device: Some(device),
            ..Filter::default()
        };
        let page = Page {
            descending: false,
            offset: 0,
            limit: 100,
        };
        let (rows, n) = list(conn, &f, Sort::Kb, page).await.unwrap();
        assert_eq!(i64::try_from(rows.len()).unwrap(), n);
        rows.iter()
            .map(|r| (r.kb.unwrap() - 5_000_000, status(&r.status).unwrap()))
            .collect()
    }

    /// The totals are what counting gives.
    async fn assert_counted(conn: &mut PgConnection) {
        for (what, sql) in [
            (
                "by company",
                "(select update_id, company_id, status, devices from rmm_update_totals
                  where devices <> 0 and company_id is not null)
                 {op}
                 (select u.update_id, d.company_id, u.status, count(*) from rmm_device_updates u
                  join rmm_devices d on d.id = u.device_id where u.status is not null
                  group by 1, 2, 3)",
            ),
            (
                "of all",
                "(select update_id, status, devices from rmm_update_totals
                  where devices <> 0 and company_id is null)
                 {op}
                 (select update_id, status, count(*) from rmm_device_updates
                  where status is not null group by 1, 2)",
            ),
            (
                "by device",
                "(select device_id, classification, severity, status, updates
                  from rmm_device_update_counts where updates <> 0)
                 {op}
                 (select u.device_id, w.classification, w.severity, u.status, count(*)
                  from rmm_device_updates u join rmm_updates w on w.id = u.update_id
                  where u.status is not null group by 1, 2, 3, 4)",
            ),
        ] {
            let (a, b) = sql.split_once("{op}").unwrap();
            let sql =
                format!("select count(*) from (({a} except {b}) union all ({b} except {a})) x");
            let wrong: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
                .fetch_one(&mut *conn)
                .await
                .unwrap();
            assert_eq!(wrong, 0, "{what}");
        }
        let wrong: i64 = sqlx::query_scalar(
            "select count(*) from rmm_device_patching h
             where (h.installed, h.pending, h.missing) <> (
                 select count(*) filter (where status = 'installed')::integer,
                        count(*) filter (where status = 'pending')::integer,
                        count(*) filter (where status = 'missing')::integer
                 from rmm_device_updates u where u.device_id = h.device_id)",
        )
        .fetch_one(conn)
        .await
        .unwrap();
        assert_eq!(wrong, 0, "of the devices");
    }

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn the_database_and_the_agents_agree_on_a_status(pool: PgPool) {
        for mode in [
            None,
            Some(Mode::DoNotDeploy),
            Some(Mode::AssessmentOnly),
            Some(Mode::Deploy),
        ] {
            let mut settings = Settings::new(false);
            if let Some(mode) = mode {
                settings.rules[0].mode = mode;
            }
            let policy = mode.map(|_| &settings);
            let text = mode.map(|m| serde_json::to_value(m).unwrap());
            for state in State::ALL {
                for (excluded, missed) in
                    [(false, false), (false, true), (true, false), (true, true)]
                {
                    let here: Option<String> =
                        sqlx::query_scalar("select rmm_update_status($1, $2, $3, $4)")
                            .bind(text.as_ref().and_then(Value::as_str))
                            .bind(state.as_str())
                            .bind(excluded)
                            .bind(missed)
                            .fetch_one(&pool)
                            .await
                            .unwrap();
                    let there = patching::status(
                        policy,
                        Classification::SecurityUpdates,
                        *state,
                        excluded,
                        missed,
                    );
                    assert_eq!(
                        here.as_deref(),
                        there.map(Status::as_str),
                        "{mode:?} {state:?} {excluded} {missed}"
                    );
                }
            }
        }
    }

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn a_report_a_policy_and_an_install_are_counted(pool: PgPool) {
        use Classification::{Drivers, SecurityUpdates, Tools};
        let conn: &mut PgConnection = &mut pool.acquire().await.unwrap();
        let bed = bed(conn).await;
        let (a, b) = (bed.devices[0], bed.devices[1]);
        assert_eq!(work(conn).await, bed.devices);
        assert!(work(conn).await.is_empty(), "nothing else applies");

        let list = vec![
            (update(1, SecurityUpdates), State::Needed),
            (update(2, SecurityUpdates), State::Installed),
            (update(3, Drivers), State::Needed),
            (update(4, Tools), State::Needed),
            (update(5, SecurityUpdates), State::RestartNeeded),
        ];
        report(conn, &[of(a, list.clone()), of(b, list[..2].to_vec())])
            .await
            .unwrap();
        assert!(has_report(&mut *conn, a, &[1; 32]).await.unwrap());
        assert!(!has_report(&mut *conn, a, &[2; 32]).await.unwrap());
        let first = [
            (1, Status::Pending),
            (2, Status::Installed),
            (3, Status::NotDeployed),
            (5, Status::Pending),
        ];
        assert_eq!(statuses(conn, a).await, first);
        assert_counted(conn).await;

        // A span has passed.
        let now = OffsetDateTime::now_utc().replace_nanosecond(0).unwrap();
        let mut said = Said {
            available: true,
            missing: vec![(update(1, SecurityUpdates).update, now)],
            ..Said::default()
        };
        assert!(say(conn, a, &said).await.unwrap());
        assert!(!say(conn, a, &said).await.unwrap(), "nothing new");
        assert_eq!(statuses(conn, a).await[0], (1, Status::Missing));
        assert_counted(conn).await;
        let shown = summary(conn, a).await.unwrap();
        assert_eq!(shown.counts[&Status::Missing], 1);
        assert_eq!(shown.policy.unwrap().name, "Desktops");
        assert_eq!(
            shown.settings,
            Some(serde_json::to_value(&bed.settings).unwrap())
        );
        assert!(shown.said.unwrap().available);

        // It fails, then a person installs it; each is recorded once.
        let mut install = Install {
            id: InstallId::new(),
            device: a,
            run: None,
            update: update(1, SecurityUpdates),
            started_at: now,
            finished_at: now,
            succeeded: false,
            error_code: Some(-2_145_124_329),
            error: "no space".into(),
            restart_needed: false,
        };
        for _ in 0..2 {
            record(conn, std::slice::from_ref(&install)).await.unwrap();
        }
        let page = Page {
            descending: true,
            offset: 0,
            limit: 10,
        };
        let (rows, n) = history(conn, &HistoryFilter::default(), page)
            .await
            .unwrap();
        assert_eq!((rows.len(), n), (1, 1));
        assert_eq!(
            (&*rows[0].installed_by, &*rows[0].error),
            ("policy", "no space")
        );
        assert_eq!(statuses(conn, a).await[0], (1, Status::Missing));

        let job = crate::jobs::NewJob {
            id: model::JobId::new(),
            what: crate::jobs::What::Install(vec![(install.update.update, 1)]),
            started_by: Some(bed.user),
            scheduled: None,
            parameters: serde_json::json!([]),
            secrets: None,
            target: &model::Target::Devices(vec![a]),
            expires_at: now + time::Duration::DAY,
        };
        let run = crate::jobs::NewRun {
            device: a,
            company: bed.company,
            site: bed.sites[0],
            status: model::RunStatus::Queued,
            reason: String::new(),
        };
        crate::jobs::create(conn, &job, &[run]).await.unwrap();
        crate::command_keys::trusted(&mut *conn, a, &[7; 32])
            .await
            .unwrap();
        let waiting = crate::jobs::pending(&mut *conn, &[7; 32], None, None)
            .await
            .unwrap();
        assert_eq!(waiting[0].what, job.what);
        install.id = InstallId::new();
        install.run = Some(waiting[0].run);
        install.succeeded = true;
        install.finished_at = now + time::Duration::SECOND;
        // Another device's run names nobody.
        let other = Install {
            id: InstallId::new(),
            device: b,
            ..install.clone()
        };
        record(conn, &[install, other]).await.unwrap();
        assert_eq!(statuses(conn, a).await[0], (1, Status::Installed));
        let f = HistoryFilter {
            by_policy: Some(false),
            on: Filter {
                device: Some(a),
                search: "kb5000001 PC-1",
                ..Filter::default()
            },
            ..HistoryFilter::default()
        };
        let (rows, _) = history(conn, &f, page).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].installer.as_deref(), Some("Ann Lee"));
        let f = HistoryFilter {
            on: Filter {
                device: Some(b),
                ..Filter::default()
            },
            ..HistoryFilter::default()
        };
        assert_eq!(history(conn, &f, page).await.unwrap().0[0].installer, None);
        assert_counted(conn).await;

        // The updates by themselves, for all, a company and a site.
        for on in [
            Filter::default(),
            Filter {
                only: Some(&[bed.company]),
                ..Filter::default()
            },
            Filter {
                site: Some(bed.sites[0]),
                ..Filter::default()
            },
        ] {
            let (rows, n) = grouped(conn, &on, page).await.unwrap();
            assert_eq!((rows.len(), n), (4, 4), "{on:?}");
            let first = rows.iter().find(|r| r.kb == Some(5_000_002)).unwrap();
            assert_eq!((first.installed, first.pending), (2, 0));
        }
        let open = Filter {
            statuses: &[Status::Pending, Status::Missing],
            search: "update",
            ..Filter::default()
        };
        assert_eq!(grouped(conn, &open, page).await.unwrap().1, 1);
        let none = Filter {
            only: Some(&[]),
            ..Filter::default()
        };
        assert_eq!(grouped(conn, &none, page).await.unwrap().1, 0);
        for sort in [
            Sort::Since,
            Sort::Title,
            Sort::Device,
            Sort::Company,
            Sort::Site,
            Sort::Status,
            Sort::Classification,
            Sort::Severity,
            Sort::InstalledBy,
        ] {
            assert_eq!(super::list(conn, &open, sort, page).await.unwrap().1, 1);
            assert_eq!(super::list(conn, &none, sort, page).await.unwrap().1, 0);
        }

        // The device is assessed again, and archived in the end.
        said.missing.clear();
        say(conn, a, &said).await.unwrap();
        report(conn, &[of(a, list[1..3].to_vec())]).await.unwrap();
        assert_eq!(statuses(conn, a).await, first[1..3]);
        assert_counted(conn).await;
        crate::devices::archive(&mut *conn, a, None).await.unwrap();
        work(conn).await;
        assert!(statuses(conn, a).await.is_empty());
        report(conn, &[of(a, list)]).await.unwrap();
        assert!(statuses(conn, a).await.is_empty(), "it is gone");
        assert_counted(conn).await;
        assert_eq!(remove_old(&mut *conn).await.unwrap(), 0);
    }

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn an_exclusion_is_for_the_devices_it_is_assigned_to(pool: PgPool) {
        let conn: &mut PgConnection = &mut pool.acquire().await.unwrap();
        let bed = bed(conn).await;
        let [a, b, c] = bed.devices[..] else {
            panic!("three devices")
        };
        let needed = vec![(update(1, Classification::SecurityUpdates), State::Needed)];
        work(conn).await;
        for d in &bed.devices {
            report(conn, &[of(*d, needed.clone())]).await.unwrap();
        }
        let group = DeviceGroupId::new();
        let members = DeviceGroupInput {
            name: "Some".into(),
            description: String::new(),
            scope: GroupScope::All,
            rules: None,
        };
        let (made, _) = crate::device_groups::save(conn, group, &members, bed.user)
            .await
            .unwrap();
        crate::device_groups::add(conn, &made, &[b]).await.unwrap();
        let id = ExclusionId::new();
        let all = bed.devices.clone();
        let mut before: Vec<DeviceId> = Vec::new();
        for (everywhere, target, on) in [
            (
                false,
                Some(ExclusionTargetInput::Company(bed.company)),
                &all[..],
            ),
            (false, Some(ExclusionTargetInput::Site(bed.sites[1])), &[c]),
            (false, Some(ExclusionTargetInput::Group(group)), &[b]),
            (false, Some(ExclusionTargetInput::Device(a)), &[a]),
            (false, None, &[]),
            (true, None, &all[..]),
        ] {
            let new = ExclusionInput::new(
                "Printers",
                "",
                &["5000001".into()],
                everywhere,
                target.into_iter().collect(),
            )
            .unwrap();
            let saved = crate::exclusions::save(conn, id, &new, bed.user)
                .await
                .unwrap();
            assert_eq!(
                saved.targets.iter().map(|t| t.target).collect::<Vec<_>>(),
                new.targets
            );
            let mut told: Vec<DeviceId> = all
                .iter()
                .filter(|d| on.contains(d) != before.contains(d))
                .copied()
                .collect();
            told.sort_unstable();
            assert_eq!(work(conn).await, told, "{target:?}");
            for d in &all {
                let is = if on.contains(d) {
                    Status::Excluded
                } else {
                    Status::Pending
                };
                assert_eq!(statuses(conn, *d).await, [(1, is)], "{target:?}");
            }
            assert_counted(conn).await;
            before = on.to_vec();
        }
        let page = Page {
            descending: true,
            offset: 0,
            limit: 10,
        };
        let (rows, _) = list(conn, &Filter::default(), Sort::Since, page)
            .await
            .unwrap();
        assert_eq!(rows[0].excluded_by, ["Printers"]);

        // Another number, a member that goes, and the exclusion that does.
        let of_group = |kb: &str| {
            let target = vec![ExclusionTargetInput::Group(group)];
            ExclusionInput::new("Printers", "", &[kb.into()], false, target).unwrap()
        };
        crate::exclusions::save(conn, id, &of_group("5000001"), bed.user)
            .await
            .unwrap();
        work(conn).await;
        crate::exclusions::save(conn, id, &of_group("5000009"), bed.user)
            .await
            .unwrap();
        assert_eq!(work(conn).await, [b]);
        let used = crate::device_groups::uses(conn, group).await.unwrap();
        assert_eq!(used[0].name, "Printers");
        assert!(
            !crate::device_groups::exclusions_go_round(conn)
                .await
                .unwrap()
        );
        crate::device_groups::remove(conn, group, &[b])
            .await
            .unwrap();
        assert_eq!(work(conn).await, [b]);
        crate::device_groups::add(conn, &made, &[a]).await.unwrap();
        assert_eq!(work(conn).await, [a]);
        crate::exclusions::delete(&mut *conn, id).await.unwrap();
        assert_eq!(work(conn).await, [a]);
        assert!(crate::exclusions::list(conn).await.unwrap().is_empty());

        let gone = ExclusionInput::new(
            "x",
            "",
            &["5000001".into()],
            false,
            vec![ExclusionTargetInput::Device(DeviceId::new())],
        )
        .unwrap();
        assert!(matches!(
            crate::exclusions::save(conn, id, &gone, bed.user).await,
            Err(Error::Invalid(_))
        ));
    }
}
