// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Packages of policies, and the sites they are assigned to.

use model::{CompanyId, Named, Package, PackageId, PackageInput, PolicyId, PolicyKind, SiteId};
use sqlx::{PgConnection, PgExecutor};
use uuid::Uuid;

use crate::Error;

fn uuids(only: Option<&[CompanyId]>) -> Option<Vec<Uuid>> {
    only.map(|o| o.iter().map(CompanyId::as_uuid).collect())
}

fn named(id: Option<Uuid>, short_id: Option<i64>, name: Option<String>) -> Option<Named<PolicyId>> {
    Some(Named {
        id: PolicyId::from_uuid(id?),
        short_id: short_id?,
        name: name?,
    })
}

macro_rules! packages {
    ($ex:expr, $rest:literal $(, $arg:expr)* $(,)?) => {
        sqlx::query!(
            r#"select k.id, k.short_id, k.name, k.description, k.is_default, k.is_built_in,
                      k.created_at, k.updated_at,
                      e.id as "endpoint_id?", e.short_id as "endpoint_short?",
                      e.name as "endpoint_name?", d.id as "desktop_id?",
                      d.short_id as "desktop_short?", d.name as "desktop_name?",
                      s.id as "server_id?", s.short_id as "server_short?",
                      s.name as "server_name?", c.id as "communicator_id?",
                      c.short_id as "communicator_short?", c.name as "communicator_name?"
               from rmm_packages k
               left join rmm_policies e on e.id = k.endpoint_policy_id
               left join rmm_policies d on d.id = k.desktop_policy_id
               left join rmm_policies s on s.id = k.server_policy_id
               left join rmm_policies c on c.id = k.communicator_policy_id
               where k.archived_at is null "# + $rest
            $(, $arg)*
        )
        .fetch_all($ex)
        .await?
        .into_iter()
        .map(|r| Package {
            id: PackageId::from_uuid(r.id),
            short_id: r.short_id,
            name: r.name,
            description: r.description,
            endpoint: named(r.endpoint_id, r.endpoint_short, r.endpoint_name),
            desktop_updates: named(r.desktop_id, r.desktop_short, r.desktop_name),
            server_updates: named(r.server_id, r.server_short, r.server_name),
            communicator: named(
                r.communicator_id,
                r.communicator_short,
                r.communicator_name,
            ),
            is_default: r.is_default,
            is_built_in: r.is_built_in,
            created_at: r.created_at,
            updated_at: r.updated_at,
        })
        .collect::<Vec<Package>>()
    };
}

/// Every package by name.
pub async fn list<'e>(ex: impl PgExecutor<'e>) -> Result<Vec<Package>, Error> {
    Ok(packages!(ex, "order by lower(k.name), k.id"))
}

pub async fn get<'e>(ex: impl PgExecutor<'e>, id: PackageId) -> Result<Package, Error> {
    packages!(ex, "and k.id = $1", id.as_uuid())
        .pop()
        .ok_or(Error::NotFound)
}

/// [`get`], locking the package until the transaction ends.
pub async fn get_for_update(conn: &mut PgConnection, id: PackageId) -> Result<Package, Error> {
    sqlx::query!(
        "select id from rmm_packages where id = $1 for update",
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
) -> Result<PackageId, Error> {
    sqlx::query_scalar!(
        "select id from rmm_packages where short_id = $1 and archived_at is null",
        short_id
    )
    .fetch_optional(ex)
    .await?
    .map(PackageId::from_uuid)
    .ok_or(Error::NotFound)
}

fn name_taken(e: sqlx::Error) -> Error {
    match e.as_database_error().and_then(|e| e.constraint()) {
        Some("rmm_packages_name_key") => Error::Conflict("a package with this name exists"),
        _ => e.into(),
    }
}

/// Stores a package, new or changed. A slot with a policy that is not there
/// or of another kind is `Invalid`.
pub async fn save(
    conn: &mut PgConnection,
    id: PackageId,
    input: &PackageInput,
) -> Result<Package, Error> {
    for (kind, policy) in input.slots() {
        // Locked, so that it is not deleted meanwhile.
        sqlx::query!(
            "select id from rmm_policies
             where id = $1 and kind = $2 and archived_at is null for share",
            policy.as_uuid(),
            kind.as_str(),
        )
        .fetch_optional(&mut *conn)
        .await?
        .ok_or(Error::Invalid(match kind {
            PolicyKind::Endpoint => "endpoint_policy_id: no such Endpoint policy",
            PolicyKind::DesktopUpdates => "desktop_policy_id: no such Desktop Updates policy",
            PolicyKind::ServerUpdates => "server_policy_id: no such Server Updates policy",
            PolicyKind::Communicator => "communicator_policy_id: no such Communicator policy",
        }))?;
    }
    sqlx::query!(
        "insert into rmm_packages (id, name, description, endpoint_policy_id, desktop_policy_id,
                                   server_policy_id, communicator_policy_id)
         values ($1, $2, $3, $4, $5, $6, $7)
         on conflict (id) do update set
             name = excluded.name, description = excluded.description,
             endpoint_policy_id = excluded.endpoint_policy_id,
             desktop_policy_id = excluded.desktop_policy_id,
             server_policy_id = excluded.server_policy_id,
             communicator_policy_id = excluded.communicator_policy_id",
        id.as_uuid(),
        input.name,
        input.description,
        input.endpoint.map(|p| p.as_uuid()),
        input.desktop_updates.map(|p| p.as_uuid()),
        input.server_updates.map(|p| p.as_uuid()),
        input.communicator.map(|p| p.as_uuid()),
    )
    .execute(&mut *conn)
    .await
    .map_err(name_taken)?;
    get(conn, id).await
}

/// Makes this package, which the caller has locked, the one of sites that
/// have none of their own.
pub async fn set_default(conn: &mut PgConnection, id: PackageId) -> Result<(), Error> {
    sqlx::query!("update rmm_packages set is_default = false where is_default")
        .execute(&mut *conn)
        .await?;
    sqlx::query!(
        "update rmm_packages set is_default = true where id = $1",
        id.as_uuid()
    )
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Deletes (archives) a package no site uses. What is archived itself goes
/// back to the default.
pub async fn archive(conn: &mut PgConnection, id: PackageId) -> Result<(), Error> {
    sqlx::query!(
        "delete from rmm_site_packages where package_id = $1",
        id.as_uuid()
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "update rmm_packages set archived_at = now() where id = $1",
        id.as_uuid()
    )
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// A site and the package that applies to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SitePackage {
    pub site_id: SiteId,
    pub site_name: String,
    pub company_id: CompanyId,
    pub company_short_id: i64,
    pub company_name: String,
    pub package: Named<PackageId>,
    /// It has none of its own.
    pub is_default: bool,
    /// How many devices it has, without archived ones.
    pub devices: i64,
}

/// The sites of the companies of `only`, or of one of them, with their
/// packages: by company, then by name.
pub async fn sites<'e>(
    ex: impl PgExecutor<'e>,
    company: Option<CompanyId>,
    only: Option<&[CompanyId]>,
) -> Result<Vec<SitePackage>, Error> {
    let only = uuids(only);
    Ok(sqlx::query!(
        r#"select s.id, s.name, c.id as company_id, c.short_id as company_short_id,
                  c.name as company_name, k.id as package_id, k.short_id as package_short_id,
                  k.name as package_name, own.package_id is null as "is_default!",
                  (select count(*) from rmm_devices d
                   where d.site_id = s.id and d.archived_at is null) as "devices!"
           from company_sites s
           join companies c on c.id = s.company_id
           left join rmm_site_packages own on own.site_id = s.id
           join rmm_packages k on case when own.package_id is null then k.is_default
                                       else k.id = own.package_id end
           where s.archived_at is null and c.archived_at is null
             and ($1::uuid is null or c.id = $1) and ($2::uuid[] is null or c.id = any($2))
           order by lower(c.name), c.id, not s.is_primary, lower(s.name), s.id"#,
        company.map(|c| c.as_uuid()),
        only.as_deref(),
    )
    .fetch_all(ex)
    .await?
    .into_iter()
    .map(|r| SitePackage {
        site_id: SiteId::from_uuid(r.id),
        site_name: r.name,
        company_id: CompanyId::from_uuid(r.company_id),
        company_short_id: r.company_short_id,
        company_name: r.company_name,
        package: Named {
            id: PackageId::from_uuid(r.package_id),
            short_id: r.package_short_id,
            name: r.package_name,
        },
        is_default: r.is_default,
        devices: r.devices,
    })
    .collect())
}

/// Assigns a package to a site, or with `None` has it use the default again.
/// Returns what it had of its own before.
pub async fn assign(
    conn: &mut PgConnection,
    site: SiteId,
    package: Option<PackageId>,
) -> Result<Option<Named<PackageId>>, Error> {
    // Locked, so that two at once come one after the other.
    sqlx::query!(
        "select id from company_sites where id = $1 for update",
        site.as_uuid()
    )
    .fetch_optional(&mut *conn)
    .await?;
    let before = sqlx::query!(
        "select k.id, k.short_id, k.name from rmm_site_packages own
         join rmm_packages k on k.id = own.package_id where own.site_id = $1",
        site.as_uuid()
    )
    .fetch_optional(&mut *conn)
    .await?
    .map(|r| Named {
        id: PackageId::from_uuid(r.id),
        short_id: r.short_id,
        name: r.name,
    });
    let Some(package) = package else {
        sqlx::query!(
            "delete from rmm_site_packages where site_id = $1",
            site.as_uuid()
        )
        .execute(conn)
        .await?;
        return Ok(before);
    };
    // Locked, so that it cannot be deleted meanwhile.
    sqlx::query!(
        "select id from rmm_packages where id = $1 and archived_at is null for share",
        package.as_uuid()
    )
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(Error::Invalid("package_id: no such package"))?;
    sqlx::query!(
        "insert into rmm_site_packages (site_id, package_id) values ($1, $2)
         on conflict (site_id) do update set package_id = excluded.package_id",
        site.as_uuid(),
        package.as_uuid(),
    )
    .execute(conn)
    .await?;
    Ok(before)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use model::DeviceId;
    use sqlx::PgPool;

    use super::*;
    use crate::{
        enrollment::tests::{enroll, facts, second_site, site},
        policies::{Affected, affected, tests::input},
    };

    async fn applies(conn: &mut PgConnection, device: DeviceId) -> [String; 3] {
        let p = crate::devices::get(&mut *conn, device)
            .await
            .unwrap()
            .policy;
        [
            p.package.name,
            p.policy.name,
            p.updates.map(|u| u.name).unwrap_or_default(),
        ]
    }

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn a_device_takes_its_policies_from_its_sites_package(pool: PgPool) {
        let conn: &mut PgConnection = &mut pool.acquire().await.unwrap();
        let (acme, hq) = site(conn, "Acme", "HQ").await;
        let branch = second_site(conn, acme, "Branch").await;
        let mut desktop = facts("desktop");
        desktop.device_type = model::DeviceType::Desktop;
        let mut server = facts("server");
        server.device_type = model::DeviceType::Server;
        let desktop = enroll(conn, acme, hq, 1, &desktop).await;
        let server = enroll(conn, acme, hq, 2, &server).await;
        let away = enroll(conn, acme, branch, 3, &facts("away")).await;
        for d in [desktop, server] {
            assert_eq!(applies(conn, d).await, ["Default", "Default", ""]);
        }

        let mut ids = Vec::new();
        for (name, kind) in [
            ("E", PolicyKind::Endpoint),
            ("D", PolicyKind::DesktopUpdates),
            ("S", PolicyKind::ServerUpdates),
        ] {
            let p = crate::policies::create(conn, &input(name, kind)).await;
            ids.push(p.unwrap().id);
        }
        let of = |endpoint, desktop_updates, server_updates| PackageInput {
            endpoint,
            desktop_updates,
            server_updates,
            ..PackageInput::new("Full", "").unwrap()
        };
        let full = PackageId::new();
        let wrong = of(Some(ids[1]), None, None);
        assert!(matches!(
            save(conn, full, &wrong).await,
            Err(Error::Invalid(_))
        ));
        let all = of(Some(ids[0]), Some(ids[1]), Some(ids[2]));
        save(conn, full, &all).await.unwrap();
        assert_eq!(assign(conn, hq, Some(full)).await.unwrap(), None);
        assert_eq!(applies(conn, desktop).await, ["Full", "E", "D"]);
        assert_eq!(applies(conn, server).await, ["Full", "E", "S"]);
        assert_eq!(applies(conn, away).await, ["Default", "Default", ""]);

        let of_change = async |conn: &mut PgConnection, change: Affected<'_>| {
            let mut ids = affected(conn, change).await.unwrap();
            ids.sort_unstable();
            ids
        };
        let both = of_change(conn, Affected::Policy(ids[0])).await;
        assert_eq!(both, [desktop, server]);
        assert_eq!(of_change(conn, Affected::Policy(ids[2])).await, [server]);
        assert_eq!(of_change(conn, Affected::Package(full)).await, both);
        assert_eq!(of_change(conn, Affected::Sites(&[hq])).await, both);
        assert_eq!(of_change(conn, Affected::DefaultPackage).await, [away]);
        assert_eq!(of_change(conn, Affected::DefaultPolicy).await, []);

        // An empty slot: the default Endpoint policy, and no patching.
        save(conn, full, &of(None, None, Some(ids[2])))
            .await
            .unwrap();
        assert_eq!(applies(conn, desktop).await, ["Full", "Default", ""]);
        assert_eq!(of_change(conn, Affected::DefaultPolicy).await, both);
        crate::policies::set_default(conn, ids[0]).await.unwrap();
        assert_eq!(applies(conn, desktop).await, ["Full", "E", ""]);

        // Another default package.
        set_default(conn, full).await.unwrap();
        assert_eq!(applies(conn, away).await[0], "Full");
        let shown = sites(&mut *conn, Some(acme), None).await.unwrap();
        assert_eq!(
            shown.iter().map(|s| s.is_default).collect::<Vec<_>>(),
            [false, true]
        );
        assert_eq!(shown.iter().map(|s| s.devices).collect::<Vec<_>>(), [2, 1]);
        assert_eq!(
            assign(conn, hq, None).await.unwrap().map(|p| p.id),
            Some(full)
        );
        assert!(sites(&mut *conn, None, Some(&[])).await.unwrap().is_empty());
        let held = crate::policies::packages(&mut *conn, None).await.unwrap();
        assert_eq!(held[&ids[2]][0].name, "Full");
        let held = crate::policies::packages(&mut *conn, Some(ids[1])).await;
        assert!(held.unwrap().is_empty());
    }

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn a_deleted_package_is_not_assigned(pool: PgPool) {
        let conn: &mut PgConnection = &mut pool.acquire().await.unwrap();
        let (_, hq) = site(conn, "Acme", "HQ").await;
        let input = PackageInput::new("A", "").unwrap();
        let id = PackageId::new();
        save(conn, id, &input).await.unwrap();
        assert!(matches!(
            save(conn, PackageId::new(), &input).await,
            Err(Error::Conflict(_))
        ));
        archive(conn, id).await.unwrap();
        assert!(matches!(
            assign(conn, hq, Some(id)).await,
            Err(Error::Invalid(_))
        ));
        assert_eq!(list(&mut *conn).await.unwrap().len(), 1);
    }
}
