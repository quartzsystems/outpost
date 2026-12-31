// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Managed devices.

use std::net::IpAddr;

use model::{
    AgentKind, AgentSeen, CompanyId, Device, DeviceFacts, DeviceId, DevicePatching, DevicePolicy,
    DeviceUninstall, Named, PackageId, PolicyId, RemoteDesktop, SiteId,
};
use sqlx::{PgConnection, PgExecutor};
use uuid::Uuid;

use crate::Error;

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
                      d.tray_problem, m.id as "communicator_id?", m.short_id as "communicator_short_id?",
                      m.name as "communicator_name?",
                      h.available as "patching_available?",
                      coalesce(h.installed, 0) as "updates_installed!",
                      coalesce(h.pending, 0) as "updates_pending!",
                      coalesce(h.missing, 0) as "updates_missing!",
                      h.restart_pending_since as "restart_pending_since?",
                      h.assessed_at as "assessed_at?",
                      n.open as "open_alerts!",
                      n.worst as worst_alert, d.created_at, d.updated_at, d.archived_at,
                      d.archive_reason, o.created_at as "uninstall_at?",
                      o.reason as uninstall_failure,
                      btrim(u.first_name || ' ' || u.last_name) as "uninstall_by?",
                      k.state as "desktop_state?", k.missing as "desktop_missing?",
                      k.reason as "desktop_reason?"
               from rmm_devices d
               join companies c on c.id = d.company_id
               join company_sites s on s.id = d.site_id
               join rmm_device_policies e on e.device_id = d.id
               join rmm_policies p on p.id = e.policy_id
               join rmm_packages g on g.id = e.package_id
               left join rmm_policies w on w.id = e.update_policy_id
               left join rmm_policies m on m.id = e.communicator_policy_id
               left join rmm_device_patching h on h.device_id = d.id
               left join rmm_uninstalls o
                 on o.device_id = d.id and o.state in ('pending', 'failed')
               left join users u on u.id = o.created_by
               left join remote_desktops k on k.device_id = d.id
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
                remote_desktop: RemoteDesktop::of(
                    stored(&r.os_family)?,
                    match r.desktop_state {
                        None => None,
                        Some(state) => Some(RemoteDesktop {
                            state: stored(&state)?,
                            missing: r
                                .desktop_missing
                                .iter()
                                .flatten()
                                .map(|p| stored(p))
                                .collect::<Result<_, _>>()?,
                            reason: r.desktop_reason.unwrap_or_default(),
                        }),
                    },
                ),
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
                    tray_problem: r.tray_problem,
                    communicator: r
                        .communicator_id
                        .zip(r.communicator_short_id)
                        .zip(r.communicator_name)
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
                archive_reason: r.archive_reason,
                uninstall: r.uninstall_at.zip(r.uninstall_by).map(|(ordered_at, user_name)| {
                    DeviceUninstall {
                        ordered_at,
                        user_name,
                        failure: r.uninstall_failure,
                    }
                }),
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

/// Archives the device; an archived one is `Conflict`. `reason` is for what no
/// person did by hand.
pub async fn archive<'e>(
    ex: impl PgExecutor<'e>,
    id: DeviceId,
    reason: Option<&str>,
) -> Result<(), Error> {
    let done = sqlx::query!(
        "update rmm_devices set archived_at = now(), archive_reason = $2
         where id = $1 and archived_at is null",
        id.as_uuid(),
        reason,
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
