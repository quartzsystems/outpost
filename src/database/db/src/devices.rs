// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Managed devices.

use std::net::IpAddr;

use model::{
    AgentKind, AgentSeen, CompanyId, Device, DeviceFacts, DeviceGroupId, DeviceId, DevicePatching,
    DevicePolicy, Named, PackageId, PolicyId, SiteId,
};
use sqlx::{PgConnection, PgExecutor};
use uuid::Uuid;

use crate::{Error, companies::patterns};

/// Devices with everything about them, for a `where` clause and what follows.
macro_rules! devices {
    ($ex:expr, $rest:literal $(, $arg:expr)* $(,)?) => {
        sqlx::query!(
            r#"select d.id, d.short_id, d.company_id, c.short_id as company_short_id,
                      c.name as company_name, d.site_id, s.name as site_name, d.name,
                      d.friendly_name, d.os_family, d.os_name, d.os_version, d.arch,
                      d.device_type, d.is_virtual, d.last_user, d.last_restart_at, d.rmm_version,
                      d.rmm_first_seen_at, d.rmm_last_seen_at, d.remote_version,
                      d.remote_first_seen_at, d.remote_last_seen_at, host(d.last_ip) as last_ip,
                      d.clock_offset, d.rmm_policy_version, d.remote_policy_version,
                      d.remote_access, p.id as policy_id, p.short_id as policy_short_id,
                      p.name as policy_name, p.version as policy_version,
                      (p.settings ->> 'terminal')::boolean as "terminal!",
                      g.id as package_id, g.short_id as package_short_id, g.name as package_name,
                      e.package_is_default as "package_is_default!", w.id as "update_policy_id?",
                      w.short_id as "update_policy_short_id?", w.name as "update_policy_name?",
                      h.available as "patching_available?",
                      coalesce(h.installed, 0) as "updates_installed!",
                      coalesce(h.pending, 0) as "updates_pending!",
                      coalesce(h.missing, 0) as "updates_missing!",
                      h.restart_pending_since as "restart_pending_since?",
                      h.assessed_at as "assessed_at?",
                      n.open as "open_alerts!",
                      n.worst as worst_alert, d.created_at, d.updated_at, d.archived_at
               from rmm_devices d
               join companies c on c.id = d.company_id
               join company_sites s on s.id = d.site_id
               join rmm_device_policies e on e.device_id = d.id
               join rmm_policies p on p.id = e.policy_id
               join rmm_packages g on g.id = e.package_id
               left join rmm_policies w on w.id = e.update_policy_id
               left join rmm_device_patching h on h.device_id = d.id
               cross join lateral (select count(*) as open, min(a.severity) as worst
                                   from rmm_alerts a
                                   where a.device_id = d.id and a.closed_at is null) n "# + $rest
            $(, $arg)*
        )
        .fetch_all($ex)
        .await?
        .into_iter()
        .map(|r| {
            Ok(Device {
                id: DeviceId::from_uuid(r.id),
                short_id: r.short_id,
                company_id: CompanyId::from_uuid(r.company_id),
                company_short_id: r.company_short_id,
                company_name: r.company_name,
                site_id: SiteId::from_uuid(r.site_id),
                site_name: r.site_name,
                friendly_name: r.friendly_name,
                facts: DeviceFacts {
                    host_name: r.name,
                    os_family: stored(&r.os_family)?,
                    os_name: r.os_name,
                    os_version: r.os_version,
                    arch: r.arch,
                    device_type: stored(&r.device_type)?,
                    is_virtual: r.is_virtual,
                    last_user: r.last_user,
                    last_restart: r.last_restart_at,
                },
                rmm: AgentSeen {
                    version: r.rmm_version,
                    first_seen_at: r.rmm_first_seen_at,
                    last_seen_at: r.rmm_last_seen_at,
                },
                remote: AgentSeen {
                    version: r.remote_version,
                    first_seen_at: r.remote_first_seen_at,
                    last_seen_at: r.remote_last_seen_at,
                },
                last_ip: r.last_ip,
                clock_offset: r.clock_offset,
                policy: DevicePolicy {
                    policy: Named {
                        id: PolicyId::from_uuid(r.policy_id),
                        short_id: r.policy_short_id,
                        name: r.policy_name,
                    },
                    version: r.policy_version,
                    updates: r
                        .update_policy_id
                        .zip(r.update_policy_short_id)
                        .zip(r.update_policy_name)
                        .map(|((id, short_id), name)| Named {
                            id: PolicyId::from_uuid(id),
                            short_id,
                            name,
                        }),
                    package: Named {
                        id: PackageId::from_uuid(r.package_id),
                        short_id: r.package_short_id,
                        name: r.package_name,
                    },
                    package_is_default: r.package_is_default,
                    rmm_version: r.rmm_policy_version,
                    remote_version: r.remote_policy_version,
                    remote_access: r.remote_access,
                    terminal: r.terminal,
                },
                patching: DevicePatching {
                    available: r.patching_available,
                    installed: r.updates_installed,
                    pending: r.updates_pending,
                    missing: r.updates_missing,
                    restart_pending_since: r.restart_pending_since,
                    assessed_at: r.assessed_at,
                },
                open_alerts: r.open_alerts,
                // "critical" sorts before "warning".
                worst_alert: r.worst_alert.as_deref().map(stored).transpose()?,
                created_at: r.created_at,
                updated_at: r.updated_at,
                archived_at: r.archived_at,
            })
        })
        .collect::<Result<Vec<Device>, Error>>()
    };
}

pub(crate) fn stored<T: std::str::FromStr<Err = model::ValidationError>>(
    text: &str,
) -> Result<T, Error> {
    text.parse()
        .map_err(|e: model::ValidationError| Error::Corrupt(e.to_string()))
}

pub async fn get<'e>(ex: impl PgExecutor<'e>, id: DeviceId) -> Result<Device, Error> {
    devices!(ex, "where d.id = $1", id.as_uuid())?
        .pop()
        .ok_or(Error::NotFound)
}

/// Those of these devices that exist, in no order.
pub async fn get_many<'e>(ex: impl PgExecutor<'e>, ids: &[DeviceId]) -> Result<Vec<Device>, Error> {
    let ids: Vec<Uuid> = ids.iter().map(DeviceId::as_uuid).collect();
    devices!(ex, "where d.id = any($1)", &ids)
}

/// [`get`], locking the device's row until the transaction ends.
pub async fn get_for_update(conn: &mut PgConnection, id: DeviceId) -> Result<Device, Error> {
    sqlx::query!(
        "select id from rmm_devices where id = $1 for update",
        id.as_uuid()
    )
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(Error::NotFound)?;
    get(conn, id).await
}

/// The id of the device with this short id.
pub async fn id_for_short_id<'e>(
    ex: impl PgExecutor<'e>,
    short_id: i64,
) -> Result<DeviceId, Error> {
    sqlx::query_scalar!("select id from rmm_devices where short_id = $1", short_id)
        .fetch_optional(ex)
        .await?
        .map(DeviceId::from_uuid)
        .ok_or(Error::NotFound)
}

/// The column a list is sorted by. Ties go by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sort {
    #[default]
    Name,
    FriendlyName,
    DeviceType,
    Company,
    Site,
    LastUser,
    LastRestart,
    Os,
    /// By the worst severity, then how many.
    Alerts,
    Compliance,
    /// How many updates are pending.
    Pending,
    Missing,
    RestartPending,
    Assessed,
    UpdatePolicy,
}

impl Sort {
    fn as_str(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::FriendlyName => "friendly_name",
            Self::DeviceType => "device_type",
            Self::Company => "company",
            Self::Site => "site",
            Self::LastUser => "last_user",
            Self::LastRestart => "last_restart",
            Self::Os => "os",
            Self::Alerts => "alerts",
            Self::Compliance => "compliance",
            Self::Pending => "pending",
            Self::Missing => "missing",
            Self::RestartPending => "restart_pending",
            Self::Assessed => "assessed",
            Self::UpdatePolicy => "update_policy",
        }
    }
}

/// A page of devices that are not archived.
#[derive(Debug, Clone)]
pub struct ListQuery<'a> {
    /// Only devices of these companies; `None` for every company.
    pub only: Option<&'a [CompanyId]>,
    /// Only devices of this company.
    pub company: Option<CompanyId>,
    /// Only devices in this group.
    pub group: Option<DeviceGroupId>,
    /// Words that must each appear in the name or friendly name.
    pub search: &'a str,
    pub sort: Sort,
    pub descending: bool,
    pub offset: i64,
    pub limit: i64,
}

#[derive(Debug, Clone)]
pub struct ListPage {
    pub devices: Vec<Device>,
    /// How many match the search.
    pub matching: i64,
    /// How many there are without it.
    pub total: i64,
}

pub async fn list(conn: &mut PgConnection, q: &ListQuery<'_>) -> Result<ListPage, Error> {
    let only: Option<Vec<Uuid>> = q.only.map(|o| o.iter().map(|id| id.as_uuid()).collect());
    let company = q.company.map(|c| c.as_uuid());
    let group = q.group.map(|g| g.as_uuid());
    let words = patterns(q.search);
    let devices = devices!(
        &mut *conn,
        r#"cross join lateral (select case $4::text
                   when 'name' then lower(d.name)
                   when 'friendly_name' then lower(d.friendly_name)
                   when 'device_type' then d.device_type || case when d.is_virtual then ' v' else '' end
                   when 'company' then lower(c.name)
                   when 'site' then lower(s.name)
                   when 'last_user' then lower(d.last_user)
                   when 'os' then lower(d.os_name || ' ' || d.os_version)
                   when 'alerts' then case n.worst when 'critical' then '2' when 'warning' then '1'
                                      else '0' end || to_char(n.open, 'FM000000')
                   when 'compliance' then to_char(h.installed * 100.0
                       / nullif(h.installed + h.pending + h.missing, 0), 'FM000.0000')
                   when 'pending' then to_char(coalesce(h.pending, 0), 'FM000000')
                   when 'missing' then to_char(coalesce(h.missing, 0), 'FM000000')
                   when 'update_policy' then lower(w.name)
               end as word,
               case $4::text when 'last_restart' then d.last_restart_at
                             when 'restart_pending' then h.restart_pending_since
                             when 'assessed' then h.assessed_at end as moment) k
           where d.archived_at is null
             and ($1::uuid[] is null or d.company_id = any($1))
             and ($2::uuid is null or d.company_id = $2)
             and ($8::uuid is null or exists (
                 select 1 from rmm_group_members m where m.group_id = $8 and m.device_id = d.id))
             and not exists (select 1 from unnest($3::text[]) w
                             where not (d.name ilike w or d.friendly_name ilike w))
           order by case when not $5 then k.word end asc nulls last,
                    case when $5 then k.word end desc nulls last,
                    case when not $5 then k.moment end asc nulls last,
                    case when $5 then k.moment end desc nulls last,
                    lower(d.name), d.id
           offset $6 limit $7"#,
        only.as_deref(),
        company,
        &words,
        q.sort.as_str(),
        q.descending,
        q.offset,
        q.limit,
        group,
    )?;
    let counts = sqlx::query!(
        r#"select count(*) as "total!",
                  count(*) filter (where not exists (
                      select 1 from unnest($3::text[]) w
                      where not (d.name ilike w or d.friendly_name ilike w))) as "matching!"
           from rmm_devices d
           where d.archived_at is null
             and ($1::uuid[] is null or d.company_id = any($1))
             and ($2::uuid is null or d.company_id = $2)
             and ($4::uuid is null or exists (
                 select 1 from rmm_group_members m where m.group_id = $4 and m.device_id = d.id))"#,
        only.as_deref(),
        company,
        &words,
        group,
    )
    .fetch_one(&mut *conn)
    .await?;
    Ok(ListPage {
        devices,
        matching: counts.matching,
        total: counts.total,
    })
}

/// Changes the friendly name, which must already be checked.
pub async fn set_friendly_name<'e>(
    ex: impl PgExecutor<'e>,
    id: DeviceId,
    name: &str,
) -> Result<(), Error> {
    sqlx::query!(
        "update rmm_devices set friendly_name = $2 where id = $1",
        id.as_uuid(),
        name
    )
    .execute(ex)
    .await?;
    Ok(())
}

/// Moves the device to another site of its company. A site of another
/// company, or an archived one, is `Invalid`.
pub async fn set_site(
    conn: &mut PgConnection,
    id: DeviceId,
    company: CompanyId,
    site: SiteId,
) -> Result<(), Error> {
    // Locked, so that it cannot be deleted meanwhile.
    sqlx::query!(
        "select id from company_sites
         where id = $1 and company_id = $2 and archived_at is null for share",
        site.as_uuid(),
        company.as_uuid(),
    )
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(Error::Invalid("unknown site"))?;
    sqlx::query!(
        "update rmm_devices set site_id = $2 where id = $1",
        id.as_uuid(),
        site.as_uuid()
    )
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Archives the device; an archived one is `Conflict`.
pub async fn archive<'e>(ex: impl PgExecutor<'e>, id: DeviceId) -> Result<(), Error> {
    let done = sqlx::query!(
        "update rmm_devices set archived_at = now() where id = $1 and archived_at is null",
        id.as_uuid()
    )
    .execute(ex)
    .await?;
    if done.rows_affected() == 0 {
        return Err(Error::Conflict("the device is already archived"));
    }
    Ok(())
}

// What the agents' connections need.

/// What a handshake is checked against.
#[derive(Debug, Clone)]
pub struct Credentials {
    pub company_id: CompanyId,
    pub public_key: Vec<u8>,
    /// The host name it last reached this instance by.
    pub server_host: String,
    pub archived: bool,
}

pub async fn credentials<'e>(
    ex: impl PgExecutor<'e>,
    id: DeviceId,
) -> Result<Option<Credentials>, Error> {
    Ok(sqlx::query!(
        r#"select company_id, public_key, server_host, archived_at is not null as "archived!"
           from rmm_devices where id = $1"#,
        id.as_uuid()
    )
    .fetch_optional(ex)
    .await?
    .map(|r| Credentials {
        company_id: CompanyId::from_uuid(r.company_id),
        public_key: r.public_key,
        server_host: r.server_host,
        archived: r.archived,
    }))
}

/// An agent that completed its handshake.
#[derive(Debug, Clone, Copy)]
pub struct Connected<'a> {
    pub agent: AgentKind,
    pub version: &'a str,
    /// The key it proved to hold, and the host name it signed.
    pub public_key: &'a [u8],
    pub server_host: &'a str,
    pub ip: Option<IpAddr>,
    /// How many seconds its clock is ahead; `None` if it did not say.
    pub clock_offset: Option<i32>,
}

/// Notes that an agent connected. False, and nothing is noted, if the device
/// was archived or got another key since the handshake was checked.
pub async fn connected<'e>(
    ex: impl PgExecutor<'e>,
    id: DeviceId,
    c: &Connected<'_>,
) -> Result<bool, Error> {
    let done = sqlx::query!(
        r#"update rmm_devices set
               server_host = $4,
               last_ip = coalesce($5::text::inet, last_ip),
               clock_offset = coalesce($7, clock_offset),
               rmm_version = case when $2 then $3 else rmm_version end,
               rmm_first_seen_at = case when $2 then coalesce(rmm_first_seen_at, now())
                                   else rmm_first_seen_at end,
               rmm_last_seen_at = case when $2 then now() else rmm_last_seen_at end,
               remote_version = case when $2 then remote_version else $3 end,
               remote_first_seen_at = case when $2 then remote_first_seen_at
                                      else coalesce(remote_first_seen_at, now()) end,
               remote_last_seen_at = case when $2 then remote_last_seen_at else now() end
           where id = $1 and archived_at is null and public_key = $6"#,
        id.as_uuid(),
        c.agent == AgentKind::Rmm,
        c.version,
        c.server_host,
        c.ip.map(|ip| ip.to_string()),
        c.public_key,
        c.clock_offset,
    )
    .execute(ex)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Moves an agent's "last seen" to now, or to `ago` before now.
pub async fn seen<'e>(
    ex: impl PgExecutor<'e>,
    id: DeviceId,
    agent: AgentKind,
    ago: std::time::Duration,
) -> Result<(), Error> {
    sqlx::query!(
        r#"update rmm_devices set
               rmm_last_seen_at = case when $2 then now() - make_interval(secs => $3)
                                  else rmm_last_seen_at end,
               remote_last_seen_at = case when $2 then remote_last_seen_at
                                     else now() - make_interval(secs => $3) end
           where id = $1"#,
        id.as_uuid(),
        agent == AgentKind::Rmm,
        ago.as_secs_f64(),
    )
    .execute(ex)
    .await?;
    Ok(())
}

/// Stores what the agent reports; whether any of it was new.
pub async fn set_facts<'e>(
    ex: impl PgExecutor<'e>,
    id: DeviceId,
    f: &DeviceFacts,
) -> Result<bool, Error> {
    let done = sqlx::query!(
        r#"update rmm_devices set
               name = $2, os_family = $3, os_name = $4, os_version = $5, arch = $6,
               device_type = $7, is_virtual = $8, last_user = $9, last_restart_at = $10
           where id = $1
             and (name, os_family, os_name, os_version, arch, device_type, is_virtual,
                  last_user, last_restart_at)
                 is distinct from ($2, $3, $4, $5, $6, $7, $8, $9, $10)"#,
        id.as_uuid(),
        f.host_name,
        f.os_family.as_str(),
        f.os_name,
        f.os_version,
        f.arch,
        f.device_type.as_str(),
        f.is_virtual,
        f.last_user,
        f.last_restart,
    )
    .execute(ex)
    .await?;
    Ok(done.rows_affected() > 0)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use sqlx::PgPool;

    use super::*;
    use crate::enrollment::tests::{enroll, facts, site};

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn lists_search_sort_and_count(pool: PgPool) {
        let conn: &mut PgConnection = &mut pool.acquire().await.unwrap();
        let (acme, hq) = site(conn, "Acme", "HQ").await;
        let (globex, main) = site(conn, "Globex", "Main").await;
        let a = enroll(conn, acme, hq, 1, &facts("alpha")).await;
        let b = enroll(conn, acme, hq, 2, &facts("bravo")).await;
        let c = enroll(conn, globex, main, 3, &facts("charlie")).await;
        set_friendly_name(&mut *conn, a, "Zulu 100%").await.unwrap();

        let all = ListQuery {
            only: None,
            company: None,
            group: None,
            search: "",
            sort: Sort::Name,
            descending: false,
            offset: 0,
            limit: 50,
        };
        let ids = |p: &ListPage| p.devices.iter().map(|d| d.id).collect::<Vec<_>>();
        let page = list(conn, &all).await.unwrap();
        assert_eq!(ids(&page), [a, b, c]);
        assert_eq!((page.total, page.matching), (3, 3));
        for (sort, descending, expected) in [
            (Sort::Name, true, [c, b, a]),
            (Sort::FriendlyName, false, [b, c, a]),
            (Sort::Company, true, [c, a, b]),
            (Sort::LastRestart, false, [a, b, c]),
        ] {
            let q = ListQuery {
                sort,
                descending,
                ..all.clone()
            };
            assert_eq!(ids(&list(conn, &q).await.unwrap()), expected, "{sort:?}");
        }

        let q = ListQuery {
            search: "100% zu",
            ..all.clone()
        };
        let page = list(conn, &q).await.unwrap();
        assert_eq!((ids(&page), page.total, page.matching), (vec![a], 3, 1));

        let only = [acme];
        let q = ListQuery {
            only: Some(&only),
            ..all.clone()
        };
        assert_eq!(list(conn, &q).await.unwrap().total, 2);
        let q = ListQuery {
            company: Some(globex),
            ..q
        };
        assert_eq!(list(conn, &q).await.unwrap().total, 0);

        archive(&mut *conn, b).await.unwrap();
        assert!(matches!(
            archive(&mut *conn, b).await,
            Err(Error::Conflict(_))
        ));
        assert_eq!(ids(&list(conn, &all).await.unwrap()), [a, c]);
    }

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn agents_are_seen_separately_and_facts_change_the_name_only(pool: PgPool) {
        let conn: &mut PgConnection = &mut pool.acquire().await.unwrap();
        let (acme, hq) = site(conn, "Acme", "HQ").await;
        let id = enroll(conn, acme, hq, 1, &facts("alpha")).await;
        let ip = Some("203.0.113.5".parse().unwrap());
        let c = Connected {
            agent: AgentKind::Rmm,
            version: "1.0.0",
            public_key: &[1; 32],
            server_host: "a.example",
            ip,
            clock_offset: Some(-40),
        };
        assert!(connected(&mut *conn, id, &c).await.unwrap());
        let other_key = Connected {
            public_key: &[2; 32],
            ..c
        };
        assert!(!connected(&mut *conn, id, &other_key).await.unwrap());
        let d = get(&mut *conn, id).await.unwrap();
        assert_eq!(d.rmm.version.as_deref(), Some("1.0.0"));
        assert!(d.rmm.first_seen_at.is_some());
        assert_eq!(d.remote, AgentSeen::default());
        assert_eq!(d.last_ip.as_deref(), Some("203.0.113.5"));
        assert_eq!(d.clock_offset, Some(-40));
        let before = d.updated_at;
        seen(
            &mut *conn,
            id,
            AgentKind::Remote,
            std::time::Duration::from_secs(60),
        )
        .await
        .unwrap();
        let d = get(&mut *conn, id).await.unwrap();
        assert!(d.remote.last_seen_at.unwrap() < d.rmm.last_seen_at.unwrap());
        assert_eq!(d.updated_at, before, "being seen is no edit");

        assert!(!set_facts(&mut *conn, id, &facts("alpha")).await.unwrap());
        assert!(set_facts(&mut *conn, id, &facts("renamed")).await.unwrap());
        let d = get(&mut *conn, id).await.unwrap();
        assert_eq!(d.facts.host_name, "renamed");
        assert_eq!(d.friendly_name, "alpha");
        assert_eq!(id_for_short_id(&mut *conn, d.short_id).await.unwrap(), id);
    }

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn a_device_moves_only_within_its_company(pool: PgPool) {
        let conn: &mut PgConnection = &mut pool.acquire().await.unwrap();
        let (acme, hq) = site(conn, "Acme", "HQ").await;
        let (_, other) = site(conn, "Globex", "Main").await;
        let id = enroll(conn, acme, hq, 1, &facts("alpha")).await;
        assert!(matches!(
            set_site(conn, id, acme, other).await,
            Err(Error::Invalid(_))
        ));
        let branch = crate::enrollment::tests::second_site(conn, acme, "Branch").await;
        set_site(conn, id, acme, branch).await.unwrap();
        assert_eq!(get(&mut *conn, id).await.unwrap().site_name, "Branch");
        // A site with devices stays.
        assert!(matches!(
            crate::sites::archive(conn, acme, branch).await,
            Err(Error::Conflict(_))
        ));
        set_site(conn, id, acme, hq).await.unwrap();
        crate::sites::archive(conn, acme, branch).await.unwrap();
        assert!(matches!(
            set_site(conn, id, acme, branch).await,
            Err(Error::Invalid(_))
        ));
    }
}
