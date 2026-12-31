// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Policies, and which ones apply to a device.

use std::collections::HashMap;

use model::{DeviceId, Named, PackageId, Policy, PolicyContent, PolicyId, PolicyInput, SiteId};
use sqlx::{PgConnection, PgExecutor};
use uuid::Uuid;

use crate::{Error, devices::stored};

fn json(content: &PolicyContent) -> Result<serde_json::Value, Error> {
    content.to_json().map_err(|e| Error::Corrupt(e.to_string()))
}

macro_rules! to_policy {
    ($r:expr) => {
        Policy {
            id: PolicyId::from_uuid($r.id),
            short_id: $r.short_id,
            name: $r.name,
            description: $r.description,
            content: PolicyContent::from_json(stored(&$r.kind)?, $r.settings)
                .map_err(|e| Error::Corrupt(format!("policy: {e}")))?,
            version: $r.version,
            is_default: $r.is_default,
            is_built_in: $r.is_built_in,
            created_at: $r.created_at,
            updated_at: $r.updated_at,
        }
    };
}

/// Every policy by name.
pub async fn list<'e>(ex: impl PgExecutor<'e>) -> Result<Vec<Policy>, Error> {
    sqlx::query!(
        "select id, kind, short_id, name, description, settings, version, is_default, is_built_in,
                created_at, updated_at
         from rmm_policies where archived_at is null order by lower(name), id"
    )
    .fetch_all(ex)
    .await?
    .into_iter()
    .map(|r| Ok(to_policy!(r)))
    .collect()
}

pub async fn get<'e>(ex: impl PgExecutor<'e>, id: PolicyId) -> Result<Policy, Error> {
    let r = sqlx::query!(
        "select id, kind, short_id, name, description, settings, version, is_default, is_built_in,
                created_at, updated_at
         from rmm_policies where id = $1 and archived_at is null",
        id.as_uuid()
    )
    .fetch_optional(ex)
    .await?
    .ok_or(Error::NotFound)?;
    Ok(to_policy!(r))
}

/// [`get`], locking the policy until the transaction ends.
pub async fn get_for_update(conn: &mut PgConnection, id: PolicyId) -> Result<Policy, Error> {
    sqlx::query!(
        "select id from rmm_policies where id = $1 for update",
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
) -> Result<PolicyId, Error> {
    sqlx::query_scalar!(
        "select id from rmm_policies where short_id = $1 and archived_at is null",
        short_id
    )
    .fetch_optional(ex)
    .await?
    .map(PolicyId::from_uuid)
    .ok_or(Error::NotFound)
}

fn name_taken(e: sqlx::Error) -> Error {
    match e.as_database_error().and_then(|e| e.constraint()) {
        Some("rmm_policies_name_key") => Error::Conflict("a policy with this name exists"),
        _ => e.into(),
    }
}

pub async fn create(conn: &mut PgConnection, new: &PolicyInput) -> Result<Policy, Error> {
    let id = PolicyId::new();
    sqlx::query!(
        "insert into rmm_policies (id, kind, name, description, settings)
         values ($1, $2, $3, $4, $5)",
        id.as_uuid(),
        new.content.kind().as_str(),
        new.name,
        new.description,
        json(&new.content)?,
    )
    .execute(&mut *conn)
    .await
    .map_err(name_taken)?;
    get(conn, id).await
}

/// Replaces a policy's name, description and settings, as a new version. Its
/// kind stays.
pub async fn update(
    conn: &mut PgConnection,
    id: PolicyId,
    new: &PolicyInput,
) -> Result<Policy, Error> {
    let done = sqlx::query!(
        "update rmm_policies set name = $2, description = $3, settings = $4,
                version = nextval('rmm_policy_version_seq')
         where id = $1 and kind = $5",
        id.as_uuid(),
        new.name,
        new.description,
        json(&new.content)?,
        new.content.kind().as_str(),
    )
    .execute(&mut *conn)
    .await
    .map_err(name_taken)?;
    if done.rows_affected() == 0 {
        return Err(Error::Invalid("the policy is of another kind"));
    }
    get(conn, id).await
}

/// Makes this Endpoint policy, which the caller has locked, the one of
/// packages that name none.
pub async fn set_default(conn: &mut PgConnection, id: PolicyId) -> Result<(), Error> {
    sqlx::query!("update rmm_policies set is_default = false where is_default")
        .execute(&mut *conn)
        .await?;
    sqlx::query!(
        "update rmm_policies set is_default = true where id = $1",
        id.as_uuid()
    )
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// The packages that hold a policy, by name; of every policy, or of one.
pub async fn packages<'e>(
    ex: impl PgExecutor<'e>,
    only: Option<PolicyId>,
) -> Result<HashMap<PolicyId, Vec<Named<PackageId>>>, Error> {
    let rows = sqlx::query!(
        r#"select u.id as "policy_id!", k.id, k.short_id, k.name
           from rmm_packages k
           cross join lateral unnest(array[k.endpoint_policy_id, k.desktop_policy_id,
                                           k.server_policy_id,
                                           k.communicator_policy_id]) u (id)
           where k.archived_at is null and u.id is not null and ($1::uuid is null or u.id = $1)
           order by lower(k.name), k.id"#,
        only.map(|id| id.as_uuid()),
    )
    .fetch_all(ex)
    .await?;
    let mut of: HashMap<_, Vec<_>> = HashMap::new();
    for r in rows {
        of.entry(PolicyId::from_uuid(r.policy_id))
            .or_default()
            .push(Named {
                id: PackageId::from_uuid(r.id),
                short_id: r.short_id,
                name: r.name,
            });
    }
    Ok(of)
}

/// Deletes (archives) a policy that no package holds.
pub async fn archive<'e>(ex: impl PgExecutor<'e>, id: PolicyId) -> Result<(), Error> {
    sqlx::query!(
        "update rmm_policies set archived_at = now() where id = $1",
        id.as_uuid()
    )
    .execute(ex)
    .await?;
    Ok(())
}

/// Whose devices' policies may have changed.
#[derive(Debug, Clone, Copy)]
pub enum Affected<'a> {
    /// The policy itself was edited.
    Policy(PolicyId),
    /// Another Endpoint policy is the default.
    DefaultPolicy,
    /// The package was edited.
    Package(PackageId),
    /// Another package is the default.
    DefaultPackage,
    /// They got another package, or lost theirs.
    Sites(&'a [SiteId]),
}

/// The devices whose policy may have changed, that are not archived.
pub async fn affected<'e>(
    ex: impl PgExecutor<'e>,
    change: Affected<'_>,
) -> Result<Vec<DeviceId>, Error> {
    let (mut policy, mut package, mut sites) = (None, None, Vec::new());
    match change {
        Affected::Policy(id) => policy = Some(id.as_uuid()),
        Affected::Package(id) => package = Some(id.as_uuid()),
        Affected::Sites(ids) => sites = ids.iter().map(SiteId::as_uuid).collect(),
        Affected::DefaultPolicy | Affected::DefaultPackage => {}
    }
    Ok(sqlx::query_scalar!(
        r#"select d.id from rmm_devices d
           join rmm_device_policies e on e.device_id = d.id
           join rmm_packages k on k.id = e.package_id
           where d.archived_at is null
             and ($1 in (e.policy_id, e.update_policy_id, e.communicator_policy_id) or e.package_id = $2
                  or d.site_id = any($3) or ($4 and k.endpoint_policy_id is null)
                  or ($5 and e.package_is_default))"#,
        policy,
        package,
        &sites,
        matches!(change, Affected::DefaultPolicy),
        matches!(change, Affected::DefaultPackage),
    )
    .fetch_all(ex)
    .await?
    .into_iter()
    .map(DeviceId::from_uuid)
    .collect())
}

/// Which Endpoint policy applies to each of these devices, and the policies
/// themselves.
pub async fn effective(
    conn: &mut PgConnection,
    devices: &[DeviceId],
) -> Result<(Vec<(DeviceId, PolicyId)>, Vec<Policy>), Error> {
    let ids: Vec<Uuid> = devices.iter().map(DeviceId::as_uuid).collect();
    let of: Vec<(DeviceId, PolicyId)> = sqlx::query!(
        r#"select device_id as "device_id!", policy_id as "policy_id!"
           from rmm_device_policies where device_id = any($1)"#,
        &ids
    )
    .fetch_all(&mut *conn)
    .await?
    .into_iter()
    .map(|r| {
        (
            DeviceId::from_uuid(r.device_id),
            PolicyId::from_uuid(r.policy_id),
        )
    })
    .collect();
    let mut wanted: Vec<Uuid> = of.iter().map(|(_, p)| p.as_uuid()).collect();
    wanted.sort_unstable();
    wanted.dedup();
    let policies = sqlx::query!(
        "select id, kind, short_id, name, description, settings, version, is_default, is_built_in,
                created_at, updated_at
         from rmm_policies where id = any($1)",
        &wanted
    )
    .fetch_all(&mut *conn)
    .await?
    .into_iter()
    .map(|r| Ok(to_policy!(r)))
    .collect::<Result<_, Error>>()?;
    Ok((of, policies))
}

/// Notes the version an agent says it runs; whether that is news.
pub async fn applied<'e>(
    ex: impl PgExecutor<'e>,
    device: DeviceId,
    agent: model::AgentKind,
    version: i64,
    remote_access: bool,
) -> Result<bool, Error> {
    let done = sqlx::query!(
        r#"update rmm_devices set
               rmm_policy_version = case when $2 then $3 else rmm_policy_version end,
               remote_policy_version = case when $2 then remote_policy_version else $3 end,
               remote_access = case when $2 then remote_access else $4 end
           where id = $1 and case when $2 then rmm_policy_version is distinct from $3
                             else (remote_policy_version, remote_access)
                                  is distinct from ($3, $4) end"#,
        device.as_uuid(),
        agent == model::AgentKind::Rmm,
        version,
        remote_access,
    )
    .execute(ex)
    .await?;
    Ok(done.rows_affected() > 0)
}

#[cfg(test)]
pub(crate) mod tests {
    #![allow(clippy::unwrap_used)]

    use model::{
        Check, CheckKind, CommunicatorSettings, PolicyFeatures, PolicyKind, PolicySettings,
        SessionSettings, Severity, TraySettings,
    };
    use sqlx::PgPool;

    use super::*;

    pub fn input(name: &str, kind: PolicyKind) -> PolicyInput {
        let checks = vec![Check {
            id: model::check_id(None),
            name: "CPU".into(),
            severity: Severity::Warning,
            enabled: true,
            kind: CheckKind::Cpu {
                percent: 80,
                minutes: 5,
            },
        }];
        let features = PolicyFeatures {
            remote_access: false,
            scripts: true,
            terminal: true,
        };
        let content = match kind {
            PolicyKind::Endpoint => {
                PolicyContent::Endpoint(PolicySettings::new(checks, true, features).unwrap())
            }
            PolicyKind::DesktopUpdates => {
                PolicyContent::DesktopUpdates(patching::Settings::new(false))
            }
            PolicyKind::ServerUpdates => {
                PolicyContent::ServerUpdates(patching::Settings::new(true))
            }
            PolicyKind::Communicator => PolicyContent::Communicator(
                CommunicatorSettings::new(TraySettings::default(), SessionSettings::default())
                    .unwrap(),
            ),
        };
        PolicyInput::new(name, "", content).unwrap()
    }

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn the_default_policy_is_there(pool: PgPool) {
        let all = list(&pool).await.unwrap();
        assert_eq!(all.len(), 1);
        let p = &all[0];
        assert!(p.is_default && p.is_built_in);
        let s = p.content.endpoint().unwrap();
        assert!(s.remote_access && s.email);
        // As the model would have written it itself.
        let features = PolicyFeatures {
            remote_access: true,
            scripts: true,
            terminal: true,
        };
        let again = PolicySettings::new(s.checks.clone(), true, features).unwrap();
        assert_eq!(&again, s);
        assert_eq!(s.enabled().count(), 5);
    }

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn versions_grow_and_names_are_unique_within_a_kind(pool: PgPool) {
        let conn: &mut PgConnection = &mut pool.acquire().await.unwrap();
        let a = create(conn, &input("A", PolicyKind::Endpoint))
            .await
            .unwrap();
        let b = create(conn, &input("B", PolicyKind::Endpoint))
            .await
            .unwrap();
        assert!(b.version > a.version);
        let a2 = update(conn, a.id, &input("A2", PolicyKind::Endpoint))
            .await
            .unwrap();
        assert!(a2.version > b.version);
        assert!(matches!(
            update(conn, a.id, &input("A2", PolicyKind::ServerUpdates)).await,
            Err(Error::Invalid(_))
        ));
        assert!(matches!(
            create(conn, &input("a2", PolicyKind::Endpoint)).await,
            Err(Error::Conflict(_))
        ));
        let desktops = create(conn, &input("a2", PolicyKind::DesktopUpdates))
            .await
            .unwrap();
        assert_eq!(desktops.content.kind(), PolicyKind::DesktopUpdates);

        archive(&mut *conn, b.id).await.unwrap();
        assert!(matches!(get(&mut *conn, b.id).await, Err(Error::NotFound)));
        // The name is free again.
        create(conn, &input("b", PolicyKind::Endpoint))
            .await
            .unwrap();
    }
}
