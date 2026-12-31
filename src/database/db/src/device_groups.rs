// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Groups of devices, and who is in them.
//!
//! What a dynamic group holds is stored like the members of a static one.
//! Its rules become part of a query here: the text of the query comes from
//! this file alone, and everything a person typed is bound to it.
//!
//! Whoever changes members holds [`lock`]: rules may name other groups, and
//! two that work at once could each miss what the other did.

use std::collections::{HashMap, HashSet};

use model::{
    AgentVersionOp, AmountOp, CompanyId, Condition, DeviceGroup, DeviceGroupId, DeviceGroupInput,
    DeviceId, DeviceType, GroupScope, HasOp, IsOp, Match, NameOp, Rules, SeenOp, SiteId, TextOp,
    UserId, VersionOp, VersionTextOp,
};
use sqlx::{PgConnection, PgExecutor, Postgres, QueryBuilder};
use uuid::Uuid;

use crate::Error;

/// A device that joined or left a group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Change {
    pub group: DeviceGroupId,
    pub device: DeviceId,
    pub company: CompanyId,
    pub joined: bool,
}

fn uuids(only: Option<&[CompanyId]>) -> Option<Vec<Uuid>> {
    only.map(|o| o.iter().map(CompanyId::as_uuid).collect())
}

fn device_uuids(ids: &[DeviceId]) -> Vec<Uuid> {
    ids.iter().map(DeviceId::as_uuid).collect()
}

fn read_rules(rules: Option<serde_json::Value>) -> Result<Option<Rules>, Error> {
    rules
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| Error::Corrupt(e.to_string()))
}

macro_rules! groups {
    ($ex:expr, $rest:literal $(, $arg:expr)* $(,)?) => {
        sqlx::query!(
            r#"select g.id, g.short_id, g.name, g.description, g.company_id, g.site_id,
                      g.rules, g.created_by, g.created_at, g.updated_at,
                      btrim(u.first_name || ' ' || u.last_name) as "created_by_name!",
                      c.id as "in_company?", c.name as "company_name?", s.name as "site_name?"
               from rmm_groups g
               join users u on u.id = g.created_by
               left join company_sites s on s.id = g.site_id
               left join companies c on c.id = coalesce(g.company_id, s.company_id)
               where g.archived_at is null "# + $rest
            $(, $arg)*
        )
        .fetch_all($ex)
        .await?
        .into_iter()
        .map(|r| {
            Ok(DeviceGroup {
                id: DeviceGroupId::from_uuid(r.id),
                short_id: r.short_id,
                name: r.name,
                description: r.description,
                scope: match (r.company_id, r.site_id) {
                    (_, Some(id)) => GroupScope::Site(SiteId::from_uuid(id)),
                    (Some(id), None) => GroupScope::Company(CompanyId::from_uuid(id)),
                    (None, None) => GroupScope::All,
                },
                company_id: r.in_company.map(CompanyId::from_uuid),
                company_name: r.company_name,
                site_name: r.site_name,
                rules: read_rules(r.rules)?,
                created_by: UserId::from_uuid(r.created_by),
                created_by_name: r.created_by_name,
                created_at: r.created_at,
                updated_at: r.updated_at,
            })
        })
        .collect::<Result<Vec<DeviceGroup>, Error>>()
    };
}

/// The groups whose scope reaches into the companies of `only`, by name.
pub async fn list<'e>(
    ex: impl PgExecutor<'e>,
    only: Option<&[CompanyId]>,
) -> Result<Vec<DeviceGroup>, Error> {
    let only = uuids(only);
    groups!(
        ex,
        "and (c.id is null or $1::uuid[] is null or c.id = any($1))
         order by lower(g.name), g.id",
        only.as_deref(),
    )
}

/// The groups a device is in, by name.
pub async fn of_device<'e>(
    ex: impl PgExecutor<'e>,
    device: DeviceId,
) -> Result<Vec<DeviceGroup>, Error> {
    groups!(
        ex,
        "and exists (select 1 from rmm_group_members m
                     where m.group_id = g.id and m.device_id = $1)
         order by lower(g.name), g.id",
        device.as_uuid(),
    )
}

pub async fn get<'e>(ex: impl PgExecutor<'e>, id: DeviceGroupId) -> Result<DeviceGroup, Error> {
    groups!(ex, "and g.id = $1", id.as_uuid())?
        .pop()
        .ok_or(Error::NotFound)
}

/// [`get`], locking the group until the transaction ends.
pub async fn get_for_update(
    conn: &mut PgConnection,
    id: DeviceGroupId,
) -> Result<DeviceGroup, Error> {
    sqlx::query!(
        "select id from rmm_groups where id = $1 for update",
        id.as_uuid()
    )
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(Error::NotFound)?;
    get(conn, id).await
}

pub async fn id_for_short_id<'e>(
    ex: impl PgExecutor<'e>,
    short_id: i64,
) -> Result<DeviceGroupId, Error> {
    sqlx::query_scalar!(
        "select id from rmm_groups where short_id = $1 and archived_at is null",
        short_id
    )
    .fetch_optional(ex)
    .await?
    .map(DeviceGroupId::from_uuid)
    .ok_or(Error::NotFound)
}

/// How many devices of these companies each group holds; none if left out.
pub async fn counts<'e>(
    ex: impl PgExecutor<'e>,
    only: Option<&[CompanyId]>,
) -> Result<HashMap<DeviceGroupId, i64>, Error> {
    let only = uuids(only);
    Ok(sqlx::query!(
        r#"select m.group_id, count(*) as "n!" from rmm_group_members m
           join rmm_devices d on d.id = m.device_id
           where $1::uuid[] is null or d.company_id = any($1)
           group by m.group_id"#,
        only.as_deref(),
    )
    .fetch_all(ex)
    .await?
    .into_iter()
    .map(|r| (DeviceGroupId::from_uuid(r.group_id), r.n))
    .collect())
}

/// Lets one transaction at a time change groups and who is in them.
pub async fn lock(conn: &mut PgConnection) -> Result<(), Error> {
    sqlx::query!("select pg_advisory_xact_lock(hashtext('rmm_groups')) as locked")
        .fetch_one(conn)
        .await?;
    Ok(())
}

/// Something a rule names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Named {
    Company,
    Site,
    UpdatePolicy,
    Package,
    Group,
}

/// What rules name, as far as it is there: its name, and the company it is
/// in if it is in one.
pub async fn named(
    conn: &mut PgConnection,
    rules: &Rules,
) -> Result<HashMap<(Named, Uuid), (String, Option<CompanyId>)>, Error> {
    let mut wanted: HashMap<Named, Vec<Uuid>> = HashMap::new();
    for c in rules.conditions() {
        let (kind, id) = match c {
            Condition::Company { id, .. } => (Named::Company, id),
            Condition::Site { id, .. } => (Named::Site, id),
            Condition::UpdatePolicy { id, .. } => (Named::UpdatePolicy, id),
            Condition::Package { id, .. } => (Named::Package, id),
            Condition::Group { id, .. } => (Named::Group, id),
            _ => continue,
        };
        wanted.entry(kind).or_default().push(*id);
    }
    let none = Vec::new();
    let of = |kind| wanted.get(&kind).unwrap_or(&none).as_slice();
    Ok(sqlx::query!(
        r#"select 'company' as "kind!", id as "id!", name as "name!", id as company
           from companies where id = any($1) and archived_at is null
           union all
           select 'site', id, name, company_id from company_sites
           where id = any($2) and archived_at is null
           union all
           select 'policy', id, name, null from rmm_policies
           where id = any($3) and archived_at is null and kind <> 'endpoint'
           union all
           select 'package', id, name, null from rmm_packages
           where id = any($4) and archived_at is null
           union all
           select 'group', g.id, g.name, coalesce(g.company_id, s.company_id) from rmm_groups g
           left join company_sites s on s.id = g.site_id
           where g.id = any($5) and g.archived_at is null"#,
        of(Named::Company),
        of(Named::Site),
        of(Named::UpdatePolicy),
        of(Named::Package),
        of(Named::Group),
    )
    .fetch_all(conn)
    .await?
    .into_iter()
    .map(|r| {
        let kind = match r.kind.as_str() {
            "company" => Named::Company,
            "site" => Named::Site,
            "policy" => Named::UpdatePolicy,
            "package" => Named::Package,
            _ => Named::Group,
        };
        ((kind, r.id), (r.name, r.company.map(CompanyId::from_uuid)))
    })
    .collect())
}

/// The rules of every dynamic group.
async fn all_rules(conn: &mut PgConnection) -> Result<HashMap<DeviceGroupId, Rules>, Error> {
    let mut all = HashMap::new();
    for r in sqlx::query!(
        r#"select id, rules as "rules!" from rmm_groups
           where rules is not null and archived_at is null"#
    )
    .fetch_all(conn)
    .await?
    {
        if let Some(rules) = read_rules(Some(r.rules))? {
            all.insert(DeviceGroupId::from_uuid(r.id), rules);
        }
    }
    Ok(all)
}

/// Whether one of these rules' groups leads back to `id`.
pub async fn leads_back(
    conn: &mut PgConnection,
    id: DeviceGroupId,
    rules: &Rules,
) -> Result<bool, Error> {
    let all = all_rules(conn).await?;
    let mut seen = HashSet::new();
    let mut next: Vec<DeviceGroupId> = rules.group_ids().collect();
    while let Some(group) = next.pop() {
        if group == id {
            return Ok(true);
        }
        if seen.insert(group)
            && let Some(rules) = all.get(&group)
        {
            next.extend(rules.group_ids());
        }
    }
    Ok(false)
}

/// Whether an exclusion is assigned to a group whose rules, or those of a
/// group they name, look at how up to date a device is. What the exclusion
/// changes could then put the device in and out for ever.
pub async fn exclusions_go_round(conn: &mut PgConnection) -> Result<bool, Error> {
    let all = all_rules(&mut *conn).await?;
    let mut next: Vec<DeviceGroupId> = sqlx::query_scalar!(
        r#"select distinct group_id as "group_id!" from rmm_update_exclusion_targets
           where group_id is not null"#
    )
    .fetch_all(conn)
    .await?
    .into_iter()
    .map(DeviceGroupId::from_uuid)
    .collect();
    let mut seen = HashSet::new();
    while let Some(group) = next.pop() {
        if seen.insert(group)
            && let Some(rules) = all.get(&group)
        {
            if rules.look_at_compliance() {
                return Ok(true);
            }
            next.extend(rules.group_ids());
        }
    }
    Ok(false)
}

/// Stores a group, new or changed, and works out who is in it. The caller
/// holds [`lock`] and has checked what the rules name.
pub async fn save(
    conn: &mut PgConnection,
    id: DeviceGroupId,
    input: &DeviceGroupInput,
    by: UserId,
) -> Result<(DeviceGroup, Vec<Change>), Error> {
    let (company, site) = match input.scope {
        GroupScope::All => (None, None),
        GroupScope::Company(id) => (Some(id.as_uuid()), None),
        GroupScope::Site(id) => (None, Some(id.as_uuid())),
    };
    let rules = input
        .rules
        .as_ref()
        .map(serde_json::to_value)
        .transpose()
        .map_err(|e| Error::Corrupt(e.to_string()))?;
    sqlx::query!(
        "insert into rmm_groups (id, name, description, company_id, site_id, rules, created_by)
         values ($1, $2, $3, $4, $5, $6, $7)
         on conflict (id) do update set
             name = excluded.name, description = excluded.description,
             company_id = excluded.company_id, site_id = excluded.site_id,
             rules = excluded.rules",
        id.as_uuid(),
        input.name,
        input.description,
        company,
        site,
        rules,
        by.as_uuid(),
    )
    .execute(&mut *conn)
    .await?;
    let changes = match &input.rules {
        Some(rules) => evaluate(conn, id, input.scope, rules, None).await?,
        None => leave(conn, Some(id), None).await?,
    };
    ripple(conn, &changes).await?;
    let group = get(conn, id).await?;
    Ok((group, changes))
}

/// Has the groups looked at again whose rules may name one of these.
async fn ripple(conn: &mut PgConnection, changes: &[Change]) -> Result<(), Error> {
    let devices: Vec<Uuid> = changes.iter().map(|c| c.device.as_uuid()).collect();
    if !devices.is_empty() {
        sqlx::query!(
            "insert into rmm_group_work (device_id) select distinct unnest($1::uuid[])",
            &devices
        )
        .execute(conn)
        .await?;
    }
    Ok(())
}

/// Deletes (archives) a group nothing uses.
pub async fn archive(conn: &mut PgConnection, id: DeviceGroupId) -> Result<(), Error> {
    sqlx::query!(
        "delete from rmm_group_members where group_id = $1",
        id.as_uuid()
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "update rmm_groups set archived_at = now() where id = $1",
        id.as_uuid()
    )
    .execute(conn)
    .await?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserKind {
    ScheduledTask,
    /// Another group, whose rules name it.
    Group,
    Exclusion,
}

/// Something that uses a group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Use {
    pub kind: UserKind,
    pub id: Uuid,
    pub short_id: i64,
    pub name: String,
}

/// What uses a group, by name.
pub async fn uses(conn: &mut PgConnection, id: DeviceGroupId) -> Result<Vec<Use>, Error> {
    let naming: Vec<Uuid> = all_rules(conn)
        .await?
        .into_iter()
        .filter(|(_, rules)| rules.group_ids().any(|g| g == id))
        .map(|(group, _)| group.as_uuid())
        .collect();
    Ok(sqlx::query!(
        r#"select 1 as "kind!", id as "id!", short_id as "short_id!", name as "name!"
           from rmm_scheduled_tasks where group_id = $1 and archived_at is null
           union all
           select 2, x.id, x.short_id, x.name from rmm_update_exclusions x
           join rmm_update_exclusion_targets t on t.exclusion_id = x.id where t.group_id = $1
           union all
           select 3, id, short_id, name from rmm_groups where id = any($2)
           order by 1, 4, 2"#,
        id.as_uuid(),
        &naming,
    )
    .fetch_all(conn)
    .await?
    .into_iter()
    .map(|r| Use {
        kind: match r.kind {
            1 => UserKind::ScheduledTask,
            2 => UserKind::Exclusion,
            _ => UserKind::Group,
        },
        id: r.id,
        short_id: r.short_id,
        name: r.name,
    })
    .collect())
}

/// Puts devices into a static group. One that is archived or outside its
/// scope is `Invalid`. The caller holds [`lock`].
pub async fn add(
    conn: &mut PgConnection,
    group: &DeviceGroup,
    devices: &[DeviceId],
) -> Result<Vec<Change>, Error> {
    let ids = device_uuids(devices);
    let (company, site) = match group.scope {
        GroupScope::All => (None, None),
        GroupScope::Company(id) => (Some(id.as_uuid()), None),
        GroupScope::Site(id) => (None, Some(id.as_uuid())),
    };
    // Locked, so that none moves away meanwhile.
    let fitting = sqlx::query!(
        "select id from rmm_devices
         where id = any($1) and archived_at is null
           and ($2::uuid is null or company_id = $2) and ($3::uuid is null or site_id = $3)
         order by id for share",
        &ids,
        company,
        site,
    )
    .fetch_all(&mut *conn)
    .await?
    .len();
    if fitting != ids.iter().collect::<HashSet<_>>().len() {
        return Err(Error::Invalid(
            "device_ids: some of the devices are outside the group's scope",
        ));
    }
    let changes: Vec<Change> = sqlx::query!(
        r#"with added as (
               insert into rmm_group_members (group_id, device_id)
               select $1, unnest($2::uuid[]) on conflict do nothing returning device_id)
           select d.id, d.company_id from added a join rmm_devices d on d.id = a.device_id"#,
        group.id.as_uuid(),
        &ids,
    )
    .fetch_all(&mut *conn)
    .await?
    .into_iter()
    .map(|r| Change {
        group: group.id,
        device: DeviceId::from_uuid(r.id),
        company: CompanyId::from_uuid(r.company_id),
        joined: true,
    })
    .collect();
    ripple(conn, &changes).await?;
    Ok(changes)
}

/// Takes devices out of a static group. The caller holds [`lock`].
pub async fn remove(
    conn: &mut PgConnection,
    group: DeviceGroupId,
    devices: &[DeviceId],
) -> Result<Vec<Change>, Error> {
    let changes: Vec<Change> = sqlx::query!(
        r#"delete from rmm_group_members m using rmm_devices d
           where m.group_id = $1 and m.device_id = any($2) and d.id = m.device_id
           returning d.id, d.company_id"#,
        group.as_uuid(),
        &device_uuids(devices),
    )
    .fetch_all(&mut *conn)
    .await?
    .into_iter()
    .map(|r| Change {
        group,
        device: DeviceId::from_uuid(r.id),
        company: CompanyId::from_uuid(r.company_id),
        joined: false,
    })
    .collect();
    ripple(conn, &changes).await?;
    Ok(changes)
}

/// Has devices that are archived, or moved out of the scope, leave static
/// groups: this one or all, these devices or all.
async fn leave(
    conn: &mut PgConnection,
    group: Option<DeviceGroupId>,
    devices: Option<&[Uuid]>,
) -> Result<Vec<Change>, Error> {
    Ok(sqlx::query!(
        r#"delete from rmm_group_members m using rmm_devices d, rmm_groups g
           where d.id = m.device_id and g.id = m.group_id and g.rules is null
             and ($1::uuid is null or g.id = $1)
             and ($2::uuid[] is null or m.device_id = any($2))
             and (d.archived_at is not null or d.company_id <> g.company_id
                  or d.site_id <> g.site_id)
           returning g.id as group_id, d.id, d.company_id"#,
        group.map(|g| g.as_uuid()),
        devices,
    )
    .fetch_all(conn)
    .await?
    .into_iter()
    .map(|r| Change {
        group: DeviceGroupId::from_uuid(r.group_id),
        device: DeviceId::from_uuid(r.id),
        company: CompanyId::from_uuid(r.company_id),
        joined: false,
    })
    .collect())
}

/// Takes the devices that changed since they were last taken, up to `limit`
/// notes of them.
pub async fn take_changed<'e>(ex: impl PgExecutor<'e>, limit: i64) -> Result<Vec<DeviceId>, Error> {
    let taken: HashSet<Uuid> = sqlx::query_scalar!(
        "delete from rmm_group_work where id in (
             select id from rmm_group_work order by id limit $1 for update skip locked)
         returning device_id",
        limit
    )
    .fetch_all(ex)
    .await?
    .into_iter()
    .collect();
    Ok(taken.into_iter().map(DeviceId::from_uuid).collect())
}

/// Works out again which groups these devices are in, or with `None` who is
/// in every group. The caller holds [`lock`].
pub async fn refresh(
    conn: &mut PgConnection,
    devices: Option<&[DeviceId]>,
) -> Result<Vec<Change>, Error> {
    let devices = devices.map(device_uuids);
    let devices = devices.as_deref();
    let mut changes = leave(conn, None, devices).await?;
    let mut groups: Vec<DeviceGroup> = list(&mut *conn, None)
        .await?
        .into_iter()
        .filter(|g| g.rules.is_some())
        .collect();
    // A group comes after those its rules name.
    while !groups.is_empty() {
        let waiting: HashSet<DeviceGroupId> = groups.iter().map(|g| g.id).collect();
        let (mut now, later): (Vec<_>, Vec<_>) = groups.into_iter().partition(|g| {
            g.rules
                .iter()
                .flat_map(Rules::group_ids)
                .all(|id| !waiting.contains(&id))
        });
        if now.is_empty() {
            // They lead back to each other, which `leads_back` keeps out.
            now = later;
            groups = Vec::new();
        } else {
            groups = later;
        }
        for g in now {
            if let Some(rules) = &g.rules {
                changes.extend(evaluate(conn, g.id, g.scope, rules, devices).await?);
            }
        }
    }
    Ok(changes)
}

type Query = QueryBuilder<Postgres>;

/// Makes a dynamic group's members what its rules say.
async fn evaluate(
    conn: &mut PgConnection,
    group: DeviceGroupId,
    scope: GroupScope,
    rules: &Rules,
    devices: Option<&[Uuid]>,
) -> Result<Vec<Change>, Error> {
    let mut q = Query::new("with matching as materialized (select d.id from rmm_devices d where ");
    if let Some(ids) = devices {
        q.push("d.id = any(").push_bind(ids.to_vec()).push(") and ");
    }
    push_matching(&mut q, scope, rules);
    q.push("), gone as (delete from rmm_group_members m where m.group_id = ")
        .push_bind(group.as_uuid());
    if let Some(ids) = devices {
        q.push(" and m.device_id = any(")
            .push_bind(ids.to_vec())
            .push(")");
    }
    q.push(
        " and not exists (select 1 from matching x where x.id = m.device_id)
         returning m.device_id),
         new as (insert into rmm_group_members (group_id, device_id) select ",
    )
    .push_bind(group.as_uuid())
    .push(
        ", id from matching on conflict do nothing returning device_id)
         select d.id, d.company_id, c.joined from
             (select device_id, true as joined from new
              union all select device_id, false from gone) c
         join rmm_devices d on d.id = c.device_id",
    );
    let rows: Vec<(Uuid, Uuid, bool)> = q.build_query_as().fetch_all(conn).await?;
    Ok(rows
        .into_iter()
        .map(|(device, company, joined)| Change {
            group,
            device: DeviceId::from_uuid(device),
            company: CompanyId::from_uuid(company),
            joined,
        })
        .collect())
}

/// How many devices rules match, of these companies, and the first by name.
pub async fn preview(
    conn: &mut PgConnection,
    scope: GroupScope,
    rules: &Rules,
    only: Option<&[CompanyId]>,
    limit: i64,
) -> Result<(i64, Vec<DeviceId>), Error> {
    let mut q = Query::new("select d.id, count(*) over () from rmm_devices d where ");
    if let Some(only) = uuids(only) {
        q.push("d.company_id = any(").push_bind(only).push(") and ");
    }
    push_matching(&mut q, scope, rules);
    q.push(" order by lower(d.name), d.id limit ")
        .push_bind(limit);
    let rows: Vec<(Uuid, i64)> = q.build_query_as().fetch_all(conn).await?;
    Ok((
        rows.first().map_or(0, |(_, n)| *n),
        rows.into_iter()
            .map(|(id, _)| DeviceId::from_uuid(id))
            .collect(),
    ))
}

/// Which devices (`d`) a scope and rules are about.
fn push_matching(q: &mut Query, scope: GroupScope, rules: &Rules) {
    q.push("d.archived_at is null and ");
    match scope {
        GroupScope::All => {}
        GroupScope::Company(id) => {
            q.push("d.company_id = ")
                .push_bind(id.as_uuid())
                .push(" and ");
        }
        GroupScope::Site(id) => {
            q.push("d.site_id = ").push_bind(id.as_uuid()).push(" and ");
        }
    }
    let word = |m| match m {
        Match::All => " and ",
        Match::Any => " or ",
    };
    q.push("(");
    let mut first = true;
    for c in &rules.conditions {
        if !std::mem::take(&mut first) {
            q.push(word(rules.matching));
        }
        push_condition(q, c);
    }
    for g in &rules.groups {
        if !std::mem::take(&mut first) {
            q.push(word(rules.matching));
        }
        q.push("(");
        for (i, c) in g.conditions.iter().enumerate() {
            if i > 0 {
                q.push(word(g.matching));
            }
            push_condition(q, c);
        }
        q.push(")");
    }
    q.push(")");
}

/// One condition, in parentheses. It is true or false, never null.
fn push_condition(q: &mut Query, c: &Condition) {
    q.push("(");
    match c {
        Condition::Company { op, id } => {
            q.push("d.company_id").push(is(*op)).push_bind(*id);
        }
        Condition::Site { op, id } => {
            q.push("d.site_id").push(is(*op)).push_bind(*id);
        }
        Condition::Name { op, value } => push_text(q, "d.name", *op, value),
        Condition::FriendlyName { op, value } => push_text(q, "d.friendly_name", *op, value),
        Condition::LastUser { op, value } => {
            push_text(q, "coalesce(d.last_user, '')", *op, value);
        }
        Condition::OperatingSystem { op, value } => {
            q.push("d.os_family")
                .push(is(*op))
                .push_bind(value.as_str());
        }
        Condition::OsName { op, value } => push_version_text(q, "d.os_name", *op, value),
        Condition::OsVersion { op, value } => {
            let compared = matches!(op, VersionTextOp::AtLeast | VersionTextOp::Below);
            // Windows says "24H2 (26100.1742)": a build is compared with the
            // build, a release with the release.
            let column = if compared && !value.to_ascii_uppercase().contains('H') {
                r"coalesce(substring(d.os_version from '\((\d[\d.]*)\)'), d.os_version)"
            } else {
                "d.os_version"
            };
            push_version_text(q, column, *op, value);
        }
        Condition::DeviceType { value } => {
            q.push("d.device_type = ").push_bind(value.as_str());
            // Which a rule for servers has always meant, too.
            if *value == DeviceType::Server {
                q.push(" or d.device_type = 'hypervisor'");
            }
        }
        Condition::Virtual { value } => {
            q.push("d.is_virtual = ").push_bind(*value);
        }
        Condition::Architecture { value } => {
            q.push("lower(d.arch) = lower(")
                .push_bind(value.clone())
                .push(")");
        }
        Condition::Manufacturer { op, value } => {
            push_hardware(q, |q| push_name(q, "h.manufacturer", *op, value));
        }
        Condition::Model { op, value } => {
            push_hardware(q, |q| push_name(q, "h.model", *op, value));
        }
        Condition::Memory { op, value } => push_hardware(q, |q| {
            // Some systems leave out what the firmware keeps for itself.
            q.push("h.memory_bytes > 0 and round(h.memory_bytes / 1073741824.0)")
                .push(match op {
                    AmountOp::AtLeast => " >= ",
                    AmountOp::Below => " < ",
                })
                .push_bind(i64::from(*value));
        }),
        Condition::Software {
            op,
            name_op,
            name,
            version,
        } => {
            if *op == HasOp::DoesNotHave {
                // Not known of a device that has not said what it has.
                push_hardware(q, |q| {
                    q.push("true");
                });
                q.push(" and not ");
            }
            q.push("exists (select 1 from rmm_device_software s where s.device_id = d.id and ");
            push_name(q, "s.name", *name_op, name);
            if let Some(v) = version {
                q.push(" and ");
                let op = match v.op {
                    VersionOp::Is => " = ",
                    VersionOp::AtLeast => " >= ",
                    VersionOp::Below => " < ",
                };
                push_version(q, "s.version", op, &v.value);
            }
            q.push(")");
        }
        Condition::AgentVersion { op, value } => {
            let op = match op {
                AgentVersionOp::Is => " = ",
                AgentVersionOp::Below => " < ",
            };
            push_version(q, "coalesce(d.rmm_version, '')", op, value);
        }
        Condition::RestartPending { value } => {
            if !value {
                q.push("not ");
            }
            q.push(
                "exists (select 1 from rmm_device_patching u where u.device_id = d.id
                         and u.restart_pending_since is not null)",
            );
        }
        Condition::LastSeen { op, days } => {
            q.push("coalesce(d.rmm_last_seen_at, d.created_at)")
                .push(match op {
                    SeenOp::Within => " >= ",
                    SeenOp::NotWithin => " < ",
                })
                .push("now() - make_interval(days => ")
                .push_bind(days.cast_signed())
                .push(")");
        }
        Condition::UpdateCompliance { op, value } => {
            q.push(
                "exists (select 1 from rmm_device_patching u where u.device_id = d.id
                         and u.installed + u.pending + u.missing > 0
                         and u.installed * 100.0 / (u.installed + u.pending + u.missing)",
            )
            .push(match op {
                AmountOp::AtLeast => " >= ",
                AmountOp::Below => " < ",
            })
            .push_bind(i64::from(*value))
            .push(")");
        }
        Condition::UpdatePolicy { op, id } => {
            push_has(
                q,
                *op,
                "rmm_device_policies x where x.update_policy_id = ",
                *id,
            );
        }
        Condition::Package { op, id } => {
            push_has(q, *op, "rmm_device_policies x where x.package_id = ", *id);
        }
        Condition::Group { op, id } => {
            push_has(q, *op, "rmm_group_members x where x.group_id = ", *id);
        }
    }
    q.push(")");
}

const fn is(op: IsOp) -> &'static str {
    match op {
        IsOp::Is => " = ",
        IsOp::IsNot => " <> ",
    }
}

fn push_has(q: &mut Query, op: IsOp, what: &'static str, id: Uuid) {
    if op == IsOp::IsNot {
        q.push("not ");
    }
    q.push("exists (select 1 from ")
        .push(what)
        .push_bind(id)
        .push(" and x.device_id = d.id)");
}

fn push_hardware(q: &mut Query, condition: impl FnOnce(&mut Query)) {
    q.push("exists (select 1 from rmm_device_hardware h where h.device_id = d.id and ");
    condition(q);
    q.push(")");
}

/// Upper and lower case are the same.
fn push_text(q: &mut Query, column: &'static str, op: TextOp, value: &str) {
    let value = value.to_owned();
    match op {
        TextOp::Is | TextOp::IsNot => {
            q.push("lower(").push(column).push(if op == TextOp::Is {
                ") = lower("
            } else {
                ") <> lower("
            });
            q.push_bind(value).push(")");
        }
        TextOp::Contains | TextOp::DoesNotContain => {
            q.push("strpos(lower(")
                .push(column)
                .push("), lower(")
                .push_bind(value)
                .push(if op == TextOp::Contains {
                    ")) > 0"
                } else {
                    ")) = 0"
                });
        }
        TextOp::StartsWith => {
            q.push("starts_with(lower(")
                .push(column)
                .push("), lower(")
                .push_bind(value)
                .push("))");
        }
        TextOp::EndsWith => {
            q.push("starts_with(reverse(lower(")
                .push(column)
                .push(")), reverse(lower(")
                .push_bind(value)
                .push(")))");
        }
    }
}

fn push_name(q: &mut Query, column: &'static str, op: NameOp, value: &str) {
    let op = match op {
        NameOp::Is => TextOp::Is,
        NameOp::Contains => TextOp::Contains,
    };
    push_text(q, column, op, value);
}

fn push_version_text(q: &mut Query, column: &'static str, op: VersionTextOp, value: &str) {
    match op {
        VersionTextOp::Is => push_text(q, column, TextOp::Is, value),
        VersionTextOp::Contains => push_text(q, column, TextOp::Contains, value),
        VersionTextOp::AtLeast => push_version(q, column, " >= ", value),
        VersionTextOp::Below => push_version(q, column, " < ", value),
    }
}

/// Compares the numbers in two versions. What has none is no version, and
/// neither below nor above one.
fn push_version(q: &mut Query, column: &'static str, op: &'static str, value: &str) {
    q.push("(")
        .push(column)
        .push(r" ~ '\d' and version_numbers(")
        .push(column)
        .push(")")
        .push(op)
        .push("version_numbers(")
        .push_bind(value.to_owned())
        .push("))");
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use model::{DeviceFacts, DeviceType, NewUser, OsFamily, Role};
    use serde_json::{Value, json};
    use sqlx::PgPool;

    use super::*;
    use crate::{
        enrollment::tests::{enroll, facts, second_site, site},
        inventory::{Hardware, Sections, Software},
    };

    fn rules(matching: &str, conditions: Value, groups: Value) -> Rules {
        let rules = json!({ "format": 1, "match": matching, "conditions": conditions,
                            "groups": groups });
        serde_json::from_value::<Rules>(rules)
            .unwrap()
            .check()
            .unwrap()
    }

    fn one(condition: Value) -> Rules {
        rules("all", json!([condition]), json!([]))
    }

    fn software(name: &str, version: &str) -> Software {
        Software {
            name: name.to_owned(),
            version: version.to_owned(),
            publisher: String::new(),
            installed_on: None,
        }
    }

    async fn inventory(
        conn: &mut PgConnection,
        device: DeviceId,
        hash: u8,
        memory_gb: i64,
        software: &[Software],
    ) {
        let hardware = Hardware {
            manufacturer: "Dell Inc.".to_owned(),
            model: "Latitude 5440".to_owned(),
            memory_bytes: memory_gb << 30,
            ..Hardware::default()
        };
        crate::inventory::replace(
            conn,
            device,
            &[hash; 32],
            &hardware,
            &Sections::default(),
            software,
        )
        .await
        .unwrap();
    }

    async fn user(conn: &mut PgConnection) -> UserId {
        let new = NewUser::new("sam@example.com", "Sam", "", Role::Admin).unwrap();
        crate::users::create(conn, &new, "hash").await.unwrap().id
    }

    async fn members(conn: &mut PgConnection, group: DeviceGroupId) -> Vec<DeviceId> {
        sqlx::query_scalar::<_, Uuid>(
            "select device_id from rmm_group_members where group_id = $1 order by device_id",
        )
        .bind(group.as_uuid())
        .fetch_all(conn)
        .await
        .unwrap()
        .into_iter()
        .map(DeviceId::from_uuid)
        .collect()
    }

    /// What [`crate`]'s users do when devices changed.
    async fn settle(conn: &mut PgConnection) -> Vec<Change> {
        let changed = take_changed(&mut *conn, 1000).await.unwrap();
        lock(conn).await.unwrap();
        refresh(conn, Some(&changed)).await.unwrap()
    }

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn every_rule_finds_the_right_devices(pool: PgPool) {
        let conn: &mut PgConnection = &mut pool.begin().await.unwrap();
        let (acme, hq) = site(conn, "Acme", "HQ").await;
        let branch = second_site(conn, acme, "Branch").await;
        let (globex, main) = site(conn, "Globex", "Main").await;
        let laptop = DeviceFacts {
            os_family: OsFamily::Windows,
            os_name: "Windows 10 Pro".to_owned(),
            os_version: "22H2 (19045.4291)".to_owned(),
            device_type: DeviceType::Desktop,
            is_virtual: false,
            last_user: Some("ACME\\sam".to_owned()),
            ..facts("LAPTOP-1")
        };
        let server = DeviceFacts {
            os_family: OsFamily::Windows,
            os_name: "Windows Server 2025 Standard".to_owned(),
            os_version: "24H2 (26100.1742)".to_owned(),
            ..facts("SRV_100%")
        };
        let l = enroll(conn, acme, hq, 1, &laptop).await;
        let s = enroll(conn, acme, branch, 2, &server).await;
        let x = enroll(conn, globex, main, 3, &facts("db1")).await;
        inventory(
            conn,
            l,
            1,
            4,
            &[software("Mozilla Firefox (x64 en-US)", "128.0.3")],
        )
        .await;
        inventory(
            conn,
            s,
            2,
            64,
            &[
                software("Mozilla Firefox (x64 en-US)", "9.10"),
                software("7-Zip", "24.08"),
            ],
        )
        .await;
        sqlx::query("update rmm_devices set rmm_version = '0.9.0', rmm_last_seen_at = now()")
            .execute(&mut *conn)
            .await
            .unwrap();
        sqlx::query("update rmm_devices set rmm_last_seen_at = now() - interval '40 days', rmm_version = '0.10.0' where id = $1")
            .bind(x.as_uuid()).execute(&mut *conn).await.unwrap();
        sqlx::query("insert into rmm_device_patching (device_id, installed, pending, missing, restart_pending_since) values ($1, 8, 1, 1, now()), ($2, 5, 0, 0, null)")
            .bind(l.as_uuid()).bind(s.as_uuid()).execute(&mut *conn).await.unwrap();

        let firefox = |op: &str, version: Value| {
            json!({ "field": "software", "op": op,
            "name_op": "contains", "name": "firefox", "version": version })
        };
        let text = |field: &str, op: &str, value: &str| json!({ "field": field, "op": op, "value": value });
        let cases: Vec<(Value, Vec<DeviceId>)> = vec![
            (
                json!({ "field": "company", "op": "is", "id": acme }),
                vec![l, s],
            ),
            (
                json!({ "field": "company", "op": "is_not", "id": acme }),
                vec![x],
            ),
            (json!({ "field": "site", "op": "is", "id": hq }), vec![l]),
            (text("name", "is", "laptop-1"), vec![l]),
            (text("name", "is_not", "laptop-1"), vec![s, x]),
            (text("name", "contains", "_100%"), vec![s]),
            (text("name", "contains", "%"), vec![s]),
            (text("name", "does_not_contain", "1"), vec![]),
            (text("name", "starts_with", "srv"), vec![s]),
            (text("friendly_name", "ends_with", "B1"), vec![x]),
            (text("last_user", "ends_with", "\\SAM"), vec![l]),
            (text("last_user", "does_not_contain", "sam"), vec![s, x]),
            (text("operating_system", "is", "windows"), vec![l, s]),
            (text("operating_system", "is_not", "windows"), vec![x]),
            (text("os_name", "contains", "windows 10"), vec![l]),
            (text("os_name", "at_least", "2022"), vec![s]),
            (text("os_version", "at_least", "26100"), vec![s]),
            (text("os_version", "below", "26100.2000"), vec![l, s, x]),
            (text("os_version", "below", "23H2"), vec![l, x]),
            (
                json!({ "field": "device_type", "value": "desktop" }),
                vec![l],
            ),
            (json!({ "field": "virtual", "value": false }), vec![l]),
            (
                json!({ "field": "architecture", "value": "X86_64" }),
                vec![l, s, x],
            ),
            (text("manufacturer", "contains", "dell"), vec![l, s]),
            (text("model", "is", "latitude 5440"), vec![l, s]),
            (
                json!({ "field": "memory", "op": "below", "value": 8 }),
                vec![l],
            ),
            (
                json!({ "field": "memory", "op": "at_least", "value": 64 }),
                vec![s],
            ),
            (firefox("has", Value::Null), vec![l, s]),
            // The third has not said what it has.
            (
                json!({ "field": "software", "op": "does_not_have", "name_op": "is",
                     "name": "7-zip", "version": null }),
                vec![l],
            ),
            (
                firefox("has", json!({ "op": "at_least", "value": "100" })),
                vec![l],
            ),
            (
                firefox("has", json!({ "op": "below", "value": "100" })),
                vec![s],
            ),
            (
                firefox("has", json!({ "op": "is", "value": "9.10.0" })),
                vec![s],
            ),
            (text("agent_version", "below", "0.10"), vec![l, s]),
            (text("agent_version", "is", "0.10.0"), vec![x]),
            (
                json!({ "field": "restart_pending", "value": true }),
                vec![l],
            ),
            (
                json!({ "field": "restart_pending", "value": false }),
                vec![s, x],
            ),
            (
                json!({ "field": "last_seen", "op": "within", "days": 30 }),
                vec![l, s],
            ),
            (
                json!({ "field": "last_seen", "op": "not_within", "days": 30 }),
                vec![x],
            ),
            (
                json!({ "field": "update_compliance", "op": "below", "value": 81 }),
                vec![l],
            ),
            (
                json!({ "field": "update_compliance", "op": "at_least", "value": 80 }),
                vec![l, s],
            ),
            (
                json!({ "field": "update_policy", "op": "is_not", "id": Uuid::now_v7() }),
                vec![l, s, x],
            ),
            (
                json!({ "field": "package", "op": "is", "id": "019b6500-0000-7000-8000-000000000010" }),
                vec![l, s, x],
            ),
        ];
        for (condition, expected) in cases {
            let (n, mut found) = preview(conn, GroupScope::All, &one(condition.clone()), None, 20)
                .await
                .unwrap();
            found.sort_unstable();
            assert_eq!(found, expected, "{condition}");
            assert_eq!(n, i64::try_from(expected.len()).unwrap());
        }

        // The scope and the reader's companies narrow it, and groups nest.
        let nested = rules(
            "all",
            json!([text("operating_system", "is", "windows")]),
            json!([{ "match": "any", "conditions": [
                text("name", "is", "laptop-1"), json!({ "field": "memory", "op": "at_least", "value": 64 })] }]),
        );
        let any = one(firefox("has", Value::Null));
        for (scope, rules, only, expected) in [
            (GroupScope::All, &nested, None, 2),
            (GroupScope::Company(acme), &any, None, 2),
            (GroupScope::Site(hq), &any, None, 1),
            (GroupScope::Company(globex), &any, None, 0),
            (GroupScope::All, &any, Some([globex]), 0),
        ] {
            let only = only.as_ref().map(|o| o.as_slice());
            let (n, _) = preview(conn, scope, rules, only, 20).await.unwrap();
            assert_eq!(n, expected, "{scope:?}");
        }
    }

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn members_follow_the_devices(pool: PgPool) {
        let conn: &mut PgConnection = &mut pool.begin().await.unwrap();
        let by = user(conn).await;
        let (acme, hq) = site(conn, "Acme", "HQ").await;
        let branch = second_site(conn, acme, "Branch").await;
        let a = enroll(conn, acme, hq, 1, &facts("a")).await;
        let b = enroll(conn, acme, hq, 2, &facts("b")).await;
        let input =
            |name: &str, scope, rules| DeviceGroupInput::new(name, "", scope, rules).unwrap();
        lock(conn).await.unwrap();

        let has = one(
            json!({ "field": "software", "op": "has", "name_op": "contains",
                              "name": "firefox", "version": null }),
        );
        let (firefox, joined) = save(
            conn,
            DeviceGroupId::new(),
            &input("Firefox", GroupScope::Site(hq), Some(has.clone())),
            by,
        )
        .await
        .unwrap();
        assert!(joined.is_empty());
        let (others, _) = save(
            conn,
            DeviceGroupId::new(),
            &input(
                "Others",
                GroupScope::All,
                Some(one(json!(
                { "field": "group", "op": "is_not", "id": firefox.id }))),
            ),
            by,
        )
        .await
        .unwrap();
        assert_eq!(members(conn, others.id).await, [a, b]);
        let (chosen, _) = save(
            conn,
            DeviceGroupId::new(),
            &input("Chosen", GroupScope::Site(hq), None),
            by,
        )
        .await
        .unwrap();
        assert_eq!(add(conn, &chosen, &[a, b]).await.unwrap().len(), 2);
        assert!(add(conn, &chosen, &[a]).await.unwrap().is_empty());
        settle(conn).await;

        // An inventory with Firefox: into the one, and so out of the other.
        inventory(conn, a, 1, 8, &[software("Firefox", "1")]).await;
        let changes = settle(conn).await;
        assert_eq!(changes.len(), 2);
        assert_eq!(members(conn, firefox.id).await, [a]);
        assert_eq!(members(conn, others.id).await, [b]);
        assert!(take_changed(&mut *conn, 10).await.unwrap().is_empty());
        assert_eq!(counts(&mut *conn, None).await.unwrap()[&chosen.id], 2);
        assert_eq!(counts(&mut *conn, Some(&[])).await.unwrap().len(), 0);
        assert_eq!(of_device(&mut *conn, a).await.unwrap().len(), 2);

        // Out of the scope, and out of Outpost.
        crate::devices::set_site(conn, a, acme, branch)
            .await
            .unwrap();
        settle(conn).await;
        assert!(members(conn, firefox.id).await.is_empty());
        assert_eq!(members(conn, chosen.id).await, [b]);
        assert!(matches!(
            add(conn, &chosen, &[a]).await,
            Err(Error::Invalid(_))
        ));
        crate::devices::archive(&mut *conn, b, None).await.unwrap();
        settle(conn).await;
        assert!(members(conn, chosen.id).await.is_empty());
        assert_eq!(members(conn, others.id).await, [a]);

        // Being seen again after a while counts; every minute does not.
        let seen = "update rmm_devices set rmm_last_seen_at = now() - $1::text::interval";
        for (ago, noted) in [("40 days", 2), ("1 minute", 2), ("0", 0)] {
            sqlx::query(seen)
                .bind(ago)
                .execute(&mut *conn)
                .await
                .unwrap();
            assert_eq!(
                take_changed(&mut *conn, 10).await.unwrap().len(),
                noted,
                "{ago}"
            );
        }

        // What it uses, and what leads back.
        let uses = uses(conn, firefox.id).await.unwrap();
        assert_eq!((uses.len(), uses[0].kind), (1, UserKind::Group));
        let back = one(json!({ "field": "group", "op": "is", "id": others.id }));
        assert!(leads_back(conn, firefox.id, &back).await.unwrap());
        assert!(leads_back(conn, others.id, &back).await.unwrap());
        assert!(!leads_back(conn, others.id, &has).await.unwrap());
        assert_eq!(
            named(conn, &back).await.unwrap()[&(Named::Group, others.id.as_uuid())].0,
            "Others"
        );
        archive(conn, others.id).await.unwrap();
        assert!(named(conn, &back).await.unwrap().is_empty());
        assert_eq!(list(&mut *conn, Some(&[])).await.unwrap().len(), 0);
        assert_eq!(list(&mut *conn, Some(&[acme])).await.unwrap().len(), 2);
    }

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn versions_compare_by_their_numbers(pool: PgPool) {
        for (a, op, b) in [
            ("1.10", ">", "1.9"),
            ("1.0", "=", "1"),
            ("v2.0.1", ">", "2"),
            ("", "=", "none"),
            ("0.0", "<", "0.1"),
        ] {
            let sql = format!("select version_numbers($1) {op} version_numbers($2)");
            let holds: bool = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
                .bind(a)
                .bind(b)
                .fetch_one(&pool)
                .await
                .unwrap();
            assert!(holds, "{a} {op} {b}");
        }
    }
}
