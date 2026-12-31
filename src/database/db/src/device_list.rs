// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The table of devices: any of its columns to sort by and to put conditions
//! on, and searching by anything.
//!
//! The text of every query comes from this file alone: a column is one of a
//! fixed list, and everything a person typed is bound.

use std::collections::HashMap;

use model::{
    ColumnTest, CompanyId, Device, DeviceColumn, DeviceGroupId, DeviceId, LinkedDevice, SiteId,
};
use sqlx::{Connection, PgConnection, Postgres, QueryBuilder, Row, Transaction};
use uuid::Uuid;

use crate::{Error, companies::patterns, devices::get_many};

type Query = QueryBuilder<Postgres>;

/// Who is connected now, which the database does not know.
#[derive(Debug, Clone, Default)]
pub struct Presence {
    /// Whose `outpost-agent` is.
    pub online: Vec<DeviceId>,
    /// Whose `outpost-remote-agent` is.
    pub remote: Vec<DeviceId>,
    /// With a remote desktop session.
    pub in_session: Vec<DeviceId>,
}

/// Which devices a table is about before anyone searches it. Archived ones
/// never are.
#[derive(Debug, Clone, Default)]
pub struct Scope<'a> {
    /// Only devices of these companies; `None` for every company.
    pub only: Option<&'a [CompanyId]>,
    /// Only devices of this company.
    pub company: Option<CompanyId>,
    /// Only devices in this group.
    pub group: Option<DeviceGroupId>,
}

/// What can be searched for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SearchField {
    Company,
    Site,
    LastUser,
    /// Its name or friendly name.
    Device,
    SerialNumber,
    /// An IP or MAC address.
    Address,
    /// The operating system's name and version.
    Os,
    /// Manufacturer and model.
    Model,
}

impl SearchField {
    pub const ALL: [Self; 8] = [
        Self::Company,
        Self::Site,
        Self::LastUser,
        Self::Device,
        Self::SerialNumber,
        Self::Address,
        Self::Os,
        Self::Model,
    ];
}

/// What narrows a table down. All of it must hold.
#[derive(Debug, Clone, Default)]
pub struct Filter<'a> {
    pub conditions: &'a [(DeviceColumn, ColumnTest)],
    /// Words that must each appear in any of the fields.
    pub search: &'a str,
    /// This text appears in this field.
    pub found: Option<(SearchField, &'a str)>,
    pub in_company: Option<CompanyId>,
    pub site: Option<SiteId>,
    /// Exactly this one, as a suggestion gave it.
    pub last_user: Option<&'a str>,
    pub os: Option<&'a str>,
    pub model: Option<&'a str>,
}

#[derive(Debug, Clone, Default)]
pub struct ListQuery<'a> {
    pub scope: Scope<'a>,
    pub filter: Filter<'a>,
    pub sort: DeviceColumn,
    pub descending: bool,
    pub offset: i64,
    pub limit: i64,
}

#[derive(Debug, Clone)]
pub struct ListPage {
    pub devices: Vec<Device>,
    /// How many match the filter.
    pub matching: i64,
    /// How many there are without it.
    pub total: i64,
}

/// `text` for ILIKE, with its wildcards escaped.
fn escaped(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

fn containing(text: &str) -> String {
    format!("%{}%", escaped(text))
}

fn uuids(ids: &[DeviceId]) -> Vec<Uuid> {
    ids.iter().map(DeviceId::as_uuid).collect()
}

const GB: f64 = 1_073_741_824.0;

/// The tables that a column needs beside `rmm_devices d`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Table {
    Companies,
    Sites,
    Hardware,
    Storage,
    Patching,
    Policies,
    Hypervisors,
}

impl Table {
    const ALL: [(Self, &'static str); 7] = [
        (Self::Companies, " join companies c on c.id = d.company_id"),
        (Self::Sites, " join company_sites s on s.id = d.site_id"),
        (
            Self::Hardware,
            " left join rmm_device_hardware h on h.device_id = d.id",
        ),
        (
            Self::Storage,
            " left join rmm_device_storage v on v.device_id = d.id",
        ),
        (
            Self::Patching,
            " left join rmm_device_patching u on u.device_id = d.id",
        ),
        (
            Self::Policies,
            // As the view rmm_device_policies has it, in joins that stay fast
            // for all devices at once.
            " left join rmm_site_packages o on o.site_id = d.site_id
              join rmm_packages k on k.id = coalesce(o.package_id,
                  (select x.id from rmm_packages x where x.is_default))
              join rmm_policies p on p.id = coalesce(k.endpoint_policy_id,
                  (select x.id from rmm_policies x where x.is_default))
              left join rmm_policies w on w.id = case d.device_type
                  when 'desktop' then k.desktop_policy_id else k.server_policy_id end",
        ),
        (
            Self::Hypervisors,
            // Whether the person may see it is added where this is used.
            " left join rmm_guests q on q.device_id = d.id
              left join rmm_devices y on y.id = q.host_id and y.archived_at is null",
        ),
    ];

    const fn of(column: DeviceColumn) -> Option<Self> {
        use DeviceColumn as C;
        match column {
            C::Company => Some(Self::Companies),
            C::Site => Some(Self::Sites),
            C::Manufacturer
            | C::Model
            | C::SerialNumber
            | C::Processor
            | C::Memory
            | C::IpAddresses
            | C::MacAddresses => Some(Self::Hardware),
            C::Storage | C::FreeStorage => Some(Self::Storage),
            C::Compliance | C::Pending | C::Missing | C::RestartPending | C::LastAssessed => {
                Some(Self::Patching)
            }
            C::Package | C::EndpointPolicy | C::UpdatePolicy => Some(Self::Policies),
            C::Hypervisor => Some(Self::Hypervisors),
            C::Status
            | C::Name
            | C::FriendlyName
            | C::Remote
            | C::DeviceType
            | C::Os
            | C::OsVersion
            | C::LastUser
            | C::LastRestart
            | C::LastSeen
            | C::AgentVersion
            | C::EnrolledOn
            | C::Groups
            | C::Alerts => None,
        }
    }
}

/// `from rmm_devices d` with the tables these columns need.
fn push_from(q: &mut Query, scope: &Scope<'_>, columns: impl Iterator<Item = DeviceColumn>) {
    let needed: Vec<Table> = columns.filter_map(Table::of).collect();
    q.push(" from rmm_devices d");
    for (table, join) in Table::ALL {
        if needed.contains(&table) {
            q.push(join);
            // A name that is not theirs to see must not show in what is
            // found, or where it is sorted, either.
            if let (Table::Hypervisors, Some(only)) = (table, scope.only) {
                let only: Vec<Uuid> = only.iter().map(CompanyId::as_uuid).collect();
                q.push(" and y.company_id = any(").push_bind(only).push(")");
            }
        }
    }
}

/// What a condition on a column compares: null where it is not known.
/// Status, Remote and Groups have none: what they say is no column.
const fn value(column: DeviceColumn) -> &'static str {
    use DeviceColumn as C;
    match column {
        C::Status | C::Remote | C::Groups => "null",
        C::Name => "d.name",
        C::FriendlyName => "d.friendly_name",
        C::DeviceType => {
            "case when d.is_virtual then 'virtual_' || d.device_type else d.device_type end"
        }
        C::Os => "d.os_name",
        C::OsVersion => "d.os_version",
        C::LastUser => "d.last_user",
        C::LastRestart => "d.last_restart_at",
        C::LastSeen => "d.rmm_last_seen_at",
        C::AgentVersion => "d.rmm_version",
        C::EnrolledOn => "d.created_at",
        C::Company => "c.name",
        C::Site => "s.name",
        C::Manufacturer => "h.manufacturer",
        C::Model => "h.model",
        C::SerialNumber => "h.serial_number",
        C::Processor => "h.cpu_model",
        // An amount that is 0 was not reported.
        C::Memory => "nullif(h.memory_bytes, 0)",
        C::Storage => "v.total_bytes",
        C::FreeStorage => "v.free_bytes",
        C::IpAddresses => "h.ip_addresses",
        C::MacAddresses => "h.mac_addresses",
        C::Alerts => {
            "(select count(*) from rmm_alerts a where a.device_id = d.id and a.closed_at is null)"
        }
        C::Compliance => {
            "floor(u.installed * 100.0 / nullif(u.installed + u.pending + u.missing, 0))"
        }
        // Zeros of a device whose updates nobody looks after say nothing.
        C::Pending => "case when u.assessed_at is not null then u.pending end",
        C::Missing => "case when u.assessed_at is not null then u.missing end",
        C::RestartPending => "u.restart_pending_since",
        C::LastAssessed => "u.assessed_at",
        C::Package => "k.name",
        C::EndpointPolicy => "p.name",
        C::UpdatePolicy => "w.name",
        C::Hypervisor => "y.name",
    }
}

/// What a table is sorted by.
fn push_order(q: &mut Query, column: DeviceColumn, descending: bool, now: &Presence) {
    use DeviceColumn as C;
    q.push(" order by ");
    match column {
        C::Status => {
            q.push("d.id <> all(")
                .push_bind(uuids(&now.online))
                .push(")");
        }
        C::Remote => {
            q.push("case when d.id = any(")
                .push_bind(uuids(&now.in_session))
                .push(") then 0 when d.id = any(")
                .push_bind(uuids(&now.remote))
                .push(") then 1 else 2 end");
        }
        C::Groups => {
            q.push(
                "(select string_agg(lower(g.name), ', ' order by lower(g.name))
                  from rmm_group_members m join rmm_groups g on g.id = m.group_id
                  where m.device_id = d.id)",
            );
        }
        C::DeviceType => {
            q.push("d.device_type || case when d.is_virtual then ' v' else '' end");
        }
        C::Os => {
            q.push("lower(d.os_name)")
                .push(if descending { " desc" } else { "" })
                .push(", version_numbers(d.os_version)");
        }
        C::OsVersion | C::AgentVersion => {
            q.push("version_numbers(").push(value(column)).push(")");
        }
        // The worst first, then the most.
        C::Alerts => {
            q.push(
                "(select count(*) + case when bool_or(a.severity = 'critical') then 2000000
                                         when count(*) > 0 then 1000000 else 0 end
                  from rmm_alerts a where a.device_id = d.id and a.closed_at is null)",
            );
        }
        // Only valid ones are stored.
        C::IpAddresses => {
            q.push("nullif(split_part(h.ip_addresses, ' ', 1), '')::inet");
        }
        _ if matches!(column.kind(), model::ColumnKind::Text) => {
            q.push("nullif(lower(").push(value(column)).push("), '')");
        }
        _ => {
            q.push(value(column));
        }
    }
    q.push(if descending { " desc" } else { " asc" })
        .push(" nulls last, lower(d.name), d.id");
}

/// A condition, in parentheses. What is not known is not equal to anything:
/// that is null, which is as good as false here, and where it is asked for,
/// it is turned around with `is not true`.
fn push_condition(q: &mut Query, column: DeviceColumn, test: &ColumnTest, now: &Presence) {
    q.push("((");
    match test {
        ColumnTest::Is(t) => push_like(q, column, Place::Whole, t),
        ColumnTest::Contains(t) => push_like(q, column, Place::Anywhere, t),
        ColumnTest::StartsWith(t) => push_like(q, column, Place::Start, t),
        ColumnTest::IsNot(t) => {
            push_like(q, column, Place::Whole, t);
            q.push(") is not true)");
            return;
        }
        ColumnTest::DoesNotContain(t) => {
            push_like(q, column, Place::Anywhere, t);
            q.push(") is not true)");
            return;
        }
        ColumnTest::Empty | ColumnTest::NotEmpty => {
            if column == DeviceColumn::Groups {
                q.push("not exists (select 1 from rmm_group_members m where m.device_id = d.id)");
            } else {
                q.push("coalesce(").push(value(column)).push(", '') = ''");
            }
            if *test == ColumnTest::NotEmpty {
                q.push(") is not true)");
                return;
            }
        }
        ColumnTest::Equal(n) => push_number(q, column, " = ", *n),
        ColumnTest::NotEqual(n) => {
            push_number(q, column, " = ", *n);
            q.push(") is not true)");
            return;
        }
        ColumnTest::Less(n) => push_number(q, column, " < ", *n),
        ColumnTest::Greater(n) => push_number(q, column, " > ", *n),
        ColumnTest::Before(at) => {
            q.push(value(column)).push(" < ").push_bind(*at);
        }
        ColumnTest::From(at) => {
            q.push(value(column)).push(" >= ").push_bind(*at);
        }
        ColumnTest::Within(span) => {
            q.push(value(column))
                .push(" >= now() - make_interval(hours => ")
                .push_bind(i32::try_from(span.whole_hours()).unwrap_or(i32::MAX))
                .push(")");
        }
        ColumnTest::Never | ColumnTest::No => {
            q.push(value(column)).push(" is null");
        }
        ColumnTest::Yes => {
            q.push(value(column)).push(" is not null");
        }
        ColumnTest::AnyOf(of) => push_any_of(q, column, of, now),
        ColumnTest::NoneOf(of) => {
            push_any_of(q, column, of, now);
            q.push(") is not true)");
            return;
        }
    }
    q.push("))");
}

#[derive(Clone, Copy)]
enum Place {
    Whole,
    Start,
    Anywhere,
}

/// Upper and lower case are the same.
fn push_like(q: &mut Query, column: DeviceColumn, place: Place, text: &str) {
    let text = escaped(text);
    let pattern = match place {
        Place::Whole => text,
        Place::Start => format!("{text}%"),
        Place::Anywhere => format!("%{text}%"),
    };
    match column {
        // Of several, any one.
        DeviceColumn::Groups => {
            q.push(
                "exists (select 1 from rmm_group_members m join rmm_groups g on g.id = m.group_id
                         where m.device_id = d.id and g.name ilike ",
            )
            .push_bind(pattern)
            .push(")");
        }
        DeviceColumn::IpAddresses | DeviceColumn::MacAddresses
            if !matches!(place, Place::Anywhere) =>
        {
            let end = if matches!(place, Place::Whole) {
                " %"
            } else {
                ""
            };
            q.push("' ' || ")
                .push(value(column))
                .push(" || ' ' ilike ")
                .push_bind(format!("% {pattern}{end}"));
        }
        _ => {
            q.push(value(column)).push(" ilike ").push_bind(pattern);
        }
    }
}

fn push_number(q: &mut Query, column: DeviceColumn, op: &'static str, n: f64) {
    use DeviceColumn as C;
    if matches!(column, C::Memory | C::Storage | C::FreeStorage) {
        // In GB, and as equal as what people see: with one digit.
        if op == " = " {
            q.push("round((")
                .push(value(column))
                .push(") / 1073741824.0, 1) = round(")
                .push_bind(n)
                .push("::numeric, 1)");
        } else {
            q.push("(")
                .push(value(column))
                .push(")")
                .push(op)
                .push_bind(n * GB);
        }
    } else {
        q.push("(")
            .push(value(column))
            .push(")")
            .push(op)
            .push_bind(n);
    }
}

fn push_any_of(q: &mut Query, column: DeviceColumn, of: &[String], now: &Presence) {
    let has = |what: &str| of.iter().any(|o| o == what);
    match column {
        DeviceColumn::Status | DeviceColumn::Remote => {
            let mut separator = "";
            let connected = if column == DeviceColumn::Status {
                &now.online
            } else {
                &now.remote
            };
            if has("in_session") {
                q.push("d.id = any(")
                    .push_bind(uuids(&now.in_session))
                    .push(")");
                separator = " or ";
            }
            // Someone in a session is not only online.
            let free: Vec<DeviceId> = if column == DeviceColumn::Status {
                Vec::new()
            } else {
                now.in_session.clone()
            };
            if has("online") {
                q.push(separator)
                    .push("(d.id = any(")
                    .push_bind(uuids(connected))
                    .push(") and d.id <> all(")
                    .push_bind(uuids(&free))
                    .push("))");
                separator = " or ";
            }
            if has("offline") {
                q.push(separator)
                    .push("(d.id <> all(")
                    .push_bind(uuids(connected))
                    .push(") and d.id <> all(")
                    .push_bind(uuids(&free))
                    .push("))");
            }
        }
        _ => {
            q.push(value(column))
                .push(" = any(")
                .push_bind(of.to_vec())
                .push(")");
        }
    }
}

const OS: &str = "(d.os_name || ' ' || d.os_version)";
const MODEL: &str = "(x.manufacturer || ' ' || x.model)";

/// Whether a field has something like this pattern.
fn push_found(q: &mut Query, field: SearchField, pattern: &str) {
    let hardware = "d.id in (select x.device_id from rmm_device_hardware x where ";
    let pattern = pattern.to_owned();
    match field {
        SearchField::Company => {
            q.push("d.company_id in (select x.id from companies x where x.name ilike ")
                .push_bind(pattern)
                .push(")");
        }
        SearchField::Site => {
            q.push("d.site_id in (select x.id from company_sites x where x.name ilike ")
                .push_bind(pattern)
                .push(")");
        }
        SearchField::LastUser => {
            q.push("d.last_user ilike ").push_bind(pattern);
        }
        SearchField::Device => {
            q.push("(d.name ilike ")
                .push_bind(pattern.clone())
                .push(" or d.friendly_name ilike ")
                .push_bind(pattern)
                .push(")");
        }
        SearchField::SerialNumber => {
            q.push(hardware)
                .push("x.serial_number ilike ")
                .push_bind(pattern)
                .push(")");
        }
        SearchField::Address => {
            q.push(hardware)
                .push("x.ip_addresses ilike ")
                .push_bind(pattern.clone())
                .push(" or x.mac_addresses ilike ")
                // Some write them with dashes.
                .push_bind(pattern.replace('-', ":"))
                .push(")");
        }
        SearchField::Os => {
            q.push(OS).push(" ilike ").push_bind(pattern);
        }
        SearchField::Model => {
            q.push(hardware)
                .push(MODEL)
                .push(" ilike ")
                .push_bind(pattern)
                .push(")");
        }
    }
}

fn push_scope(q: &mut Query, scope: &Scope<'_>) {
    q.push(" where d.archived_at is null");
    if let Some(only) = scope.only {
        let only: Vec<Uuid> = only.iter().map(CompanyId::as_uuid).collect();
        q.push(" and d.company_id = any(").push_bind(only).push(")");
    }
    if let Some(company) = scope.company {
        q.push(" and d.company_id = ").push_bind(company.as_uuid());
    }
    if let Some(group) = scope.group {
        q.push(" and d.id in (select m.device_id from rmm_group_members m where m.group_id = ")
            .push_bind(group.as_uuid())
            .push(")");
    }
}

fn push_filter(q: &mut Query, f: &Filter<'_>, now: &Presence) {
    for (column, test) in f.conditions {
        q.push(" and ");
        push_condition(q, *column, test, now);
    }
    for word in patterns(f.search) {
        for (i, field) in SearchField::ALL.into_iter().enumerate() {
            q.push(if i == 0 { " and (" } else { " or " });
            push_found(q, field, &word);
        }
        q.push(")");
    }
    if let Some((field, text)) = f.found {
        q.push(" and ");
        push_found(q, field, &containing(text));
    }
    if let Some(company) = f.in_company {
        q.push(" and d.company_id = ").push_bind(company.as_uuid());
    }
    if let Some(site) = f.site {
        q.push(" and d.site_id = ").push_bind(site.as_uuid());
    }
    if let Some(user) = f.last_user {
        q.push(" and d.last_user = ").push_bind(user.to_owned());
    }
    if let Some(os) = f.os {
        q.push(" and ")
            .push(OS)
            .push(" = ")
            .push_bind(os.to_owned());
    }
    if let Some(model) = f.model {
        q.push(" and d.id in (select x.device_id from rmm_device_hardware x where ")
            .push(MODEL)
            .push(" = ")
            .push_bind(model.to_owned())
            .push(")");
    }
}

/// Begins what looks through all devices. Of many conditions at once
/// PostgreSQL thinks that next to nothing meets them, and would then go
/// through a whole table again for each device that does.
async fn begin(conn: &mut PgConnection) -> Result<Transaction<'_, Postgres>, Error> {
    let mut tx = conn.begin().await?;
    sqlx::query("set local enable_nestloop = off")
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}

/// A page of devices.
pub async fn list(
    conn: &mut PgConnection,
    q: &ListQuery<'_>,
    now: &Presence,
) -> Result<ListPage, Error> {
    let conditions = || q.filter.conditions.iter().map(|(c, _)| *c);
    let mut page = Query::new("select d.id, count(*) over () as matching");
    push_from(&mut page, &q.scope, conditions().chain([q.sort]));
    push_scope(&mut page, &q.scope);
    push_filter(&mut page, &q.filter, now);
    push_order(&mut page, q.sort, q.descending, now);
    page.push(" offset ").push_bind(q.offset);
    page.push(" limit ").push_bind(q.limit);
    let mut tx = begin(conn).await?;
    let rows = page.build().fetch_all(&mut *tx).await?;
    let ids = rows
        .iter()
        .map(|r| r.try_get("id").map(DeviceId::from_uuid))
        .collect::<Result<Vec<_>, _>>()?;
    let matching = match rows.first() {
        Some(r) => r.try_get("matching")?,
        None if q.offset == 0 => 0,
        // The page is past the last one.
        None => {
            let mut count = Query::new("select count(*)");
            push_from(&mut count, &q.scope, conditions());
            push_scope(&mut count, &q.scope);
            push_filter(&mut count, &q.filter, now);
            count.build_query_scalar().fetch_one(&mut *tx).await?
        }
    };
    tx.commit().await?;
    let mut count = Query::new("select count(*) from rmm_devices d");
    push_scope(&mut count, &q.scope);
    let total = count.build_query_scalar().fetch_one(&mut *conn).await?;

    let place: HashMap<DeviceId, usize> = ids.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    let mut devices = get_many(&mut *conn, &ids).await?;
    devices.sort_unstable_by_key(|d| place.get(&d.id).copied());
    Ok(ListPage {
        devices,
        matching,
        total,
    })
}

/// What a table can show of a device that [`Device`] does not have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Extra {
    pub device: DeviceId,
    /// Empty or 0 where it is not known.
    pub manufacturer: String,
    pub model: String,
    pub serial_number: String,
    pub processor: String,
    pub memory_bytes: i64,
    pub ip_addresses: Vec<String>,
    pub mac_addresses: Vec<String>,
    pub storage_bytes: Option<i64>,
    pub free_bytes: Option<i64>,
    /// Short id and name of each group it is in.
    pub groups: Vec<(i64, String)>,
    /// The one it is a virtual machine on.
    pub hypervisor: Option<LinkedDevice>,
}

pub async fn extras(conn: &mut PgConnection, ids: &[DeviceId]) -> Result<Vec<Extra>, Error> {
    let words = |text: String| text.split_whitespace().map(str::to_owned).collect();
    Ok(sqlx::query!(
        r#"select d.id as "id!", coalesce(h.manufacturer, '') as "manufacturer!",
                  coalesce(h.model, '') as "model!", coalesce(h.serial_number, '') as "serial!",
                  coalesce(h.cpu_model, '') as "processor!",
                  coalesce(h.memory_bytes, 0) as "memory!",
                  coalesce(h.ip_addresses, '') as "ips!", coalesce(h.mac_addresses, '') as "macs!",
                  v.total_bytes as "total?", v.free_bytes as "free?",
                  array(select g.short_id from rmm_group_members m
                        join rmm_groups g on g.id = m.group_id
                        where m.device_id = d.id order by lower(g.name), g.id) as "group_ids!",
                  array(select g.name from rmm_group_members m
                        join rmm_groups g on g.id = m.group_id
                        where m.device_id = d.id order by lower(g.name), g.id) as "group_names!",
                  y.id as "host?", y.short_id as "host_short_id?", y.name as "host_name?",
                  y.company_id as "host_company?"
           from rmm_devices d
           left join rmm_guests q on q.device_id = d.id
           left join rmm_devices y on y.id = q.host_id and y.archived_at is null
           left join rmm_device_hardware h on h.device_id = d.id
           left join rmm_device_storage v on v.device_id = d.id
           where d.id = any($1)"#,
        &uuids(ids),
    )
    .fetch_all(conn)
    .await?
    .into_iter()
    .map(|r| Extra {
        device: DeviceId::from_uuid(r.id),
        manufacturer: r.manufacturer,
        model: r.model,
        serial_number: r.serial,
        processor: r.processor,
        memory_bytes: r.memory,
        ip_addresses: words(r.ips),
        mac_addresses: words(r.macs),
        storage_bytes: r.total,
        free_bytes: r.free,
        groups: r.group_ids.into_iter().zip(r.group_names).collect(),
        hypervisor: (|| {
            Some(LinkedDevice {
                id: DeviceId::from_uuid(r.host?),
                short_id: r.host_short_id?,
                company: CompanyId::from_uuid(r.host_company?),
                name: r.host_name?,
            })
        })(),
    })
    .collect())
}

/// Something that a search could be for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    /// What was found: a name, a user, an address.
    pub text: String,
    /// What it belongs to: a site's company, a device's friendly name, or the
    /// device that has a serial number or an address.
    pub of: Option<String>,
    /// The company or site.
    pub id: Option<Uuid>,
    /// The device to open; the others have a number of devices.
    pub short_id: Option<i64>,
    pub devices: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestions {
    pub field: SearchField,
    pub items: Vec<Suggestion>,
    /// How many there are in all.
    pub total: i64,
}

/// What `text` could mean among these devices, `most` of each field. Those
/// that begin with it come first. Fields with nothing are left out.
pub async fn suggest(
    conn: &mut PgConnection,
    scope: &Scope<'_>,
    conditions: &[(DeviceColumn, ColumnTest)],
    text: &str,
    most: i64,
    now: &Presence,
) -> Result<Vec<Suggestions>, Error> {
    let mut tx = begin(conn).await?;
    let mut all = Vec::new();
    for field in SearchField::ALL {
        // On a company's own page there is only one.
        if field == SearchField::Company && scope.company.is_some() {
            continue;
        }
        let (what, of, id, joins) = match field {
            SearchField::Company => (
                "y.name",
                "null::text",
                "y.id",
                " join companies y on y.id = d.company_id",
            ),
            SearchField::Site => (
                "y.name",
                "z.name",
                "y.id",
                " join company_sites y on y.id = d.site_id join companies z on z.id = d.company_id",
            ),
            SearchField::LastUser => ("d.last_user", "null::text", "null::uuid", ""),
            SearchField::Device => ("d.name", "d.friendly_name", "null::uuid", ""),
            SearchField::SerialNumber => ("x.serial_number", "d.name", "null::uuid", HARDWARE),
            SearchField::Address => (
                "x.ip_addresses || ' ' || x.mac_addresses",
                "d.name",
                "null::uuid",
                HARDWARE,
            ),
            SearchField::Os => (OS, "null::text", "null::uuid", ""),
            SearchField::Model => (MODEL, "null::text", "null::uuid", HARDWARE),
        };
        let opens = matches!(
            field,
            SearchField::Device | SearchField::SerialNumber | SearchField::Address
        );
        let mut q = Query::new("select ");
        q.push(what)
            .push(" as text, ")
            .push(of)
            .push(" as of, ")
            .push(id);
        q.push(if opens {
            " as id, d.short_id, null::bigint as devices, count(*) over () as total"
        } else {
            " as id, null::bigint as short_id, count(*) as devices, count(*) over () as total"
        });
        push_from(&mut q, scope, conditions.iter().map(|(c, _)| *c));
        q.push(joins);
        push_scope(&mut q, scope);
        push_filter(
            &mut q,
            &Filter {
                conditions,
                found: Some((field, text)),
                ..Filter::default()
            },
            now,
        );
        if !opens {
            q.push(" group by 1, 2, 3");
        }
        q.push(" order by (").push(what).push(" ilike ");
        q.push_bind(format!("{}%", escaped(text)));
        q.push(") desc, lower(")
            .push(what)
            .push("), 2 limit ")
            .push_bind(most);

        let rows = q.build().fetch_all(&mut *tx).await?;
        let Some(first) = rows.first() else {
            continue;
        };
        let total = first.try_get("total")?;
        let items = rows
            .iter()
            .map(|r| {
                let found: String = r.try_get("text")?;
                Ok(Suggestion {
                    text: match field {
                        SearchField::Address => which(&found, text),
                        _ => found,
                    },
                    of: r.try_get("of")?,
                    id: r.try_get("id")?,
                    short_id: r.try_get("short_id")?,
                    devices: r.try_get("devices")?,
                })
            })
            .collect::<Result<Vec<_>, sqlx::Error>>()?;
        all.push(Suggestions {
            field,
            items,
            total,
        });
    }
    tx.commit().await?;
    Ok(all)
}

const HARDWARE: &str = " join rmm_device_hardware x on x.device_id = d.id";

/// The one of a device's addresses that was searched for.
fn which(addresses: &str, text: &str) -> String {
    let text = text.to_lowercase();
    let dashed = text.replace('-', ":");
    addresses
        .split_whitespace()
        .find(|a| {
            let a = a.to_lowercase();
            a.contains(&text) || a.contains(&dashed)
        })
        .unwrap_or(addresses)
        .to_owned()
}

#[cfg(test)]
mod tests;
