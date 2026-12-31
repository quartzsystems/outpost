// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Communicator policies as devices get them, and their icons.

use std::collections::HashMap;

use model::{CommunicatorSettings, DeviceId, OffsetDateTime, PolicyContent, PolicyId, PolicyKind};
use sqlx::{PgConnection, PgExecutor};
use uuid::Uuid;

use crate::Error;

/// What a device shows, with the names it needs for that.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Communicator {
    pub device: DeviceId,
    /// As the device calls itself.
    pub host_name: String,
    /// Empty if it was given none.
    pub friendly_name: String,
    pub company: String,
    pub site: String,
    /// `None` without a Communicator policy.
    pub policy: Option<PolicyId>,
}

impl Communicator {
    /// As people know the device.
    pub fn device_name(&self) -> &str {
        match &*self.friendly_name {
            "" => &self.host_name,
            name => name,
        }
    }
}

/// What a Communicator policy says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    pub version: i64,
    pub settings: CommunicatorSettings,
    /// A PNG; `None` for Outpost's own.
    pub icon: Option<Vec<u8>>,
}

/// What each of these devices shows, and the policies that say it.
pub async fn of_devices(
    conn: &mut PgConnection,
    devices: &[DeviceId],
) -> Result<(Vec<Communicator>, HashMap<PolicyId, Said>), Error> {
    let ids: Vec<Uuid> = devices.iter().map(DeviceId::as_uuid).collect();
    let of: Vec<Communicator> = sqlx::query!(
        r#"select d.id, d.name, d.friendly_name, c.name as company, s.name as site,
                  e.communicator_policy_id as "policy?"
           from rmm_devices d
           join companies c on c.id = d.company_id
           join company_sites s on s.id = d.site_id
           join rmm_device_policies e on e.device_id = d.id
           where d.id = any($1) and d.archived_at is null"#,
        &ids
    )
    .fetch_all(&mut *conn)
    .await?
    .into_iter()
    .map(|r| Communicator {
        device: DeviceId::from_uuid(r.id),
        host_name: r.name,
        friendly_name: r.friendly_name,
        company: r.company,
        site: r.site,
        policy: r.policy.map(PolicyId::from_uuid),
    })
    .collect();
    let mut wanted: Vec<Uuid> = of
        .iter()
        .filter_map(|c| Some(c.policy?.as_uuid()))
        .collect();
    wanted.sort_unstable();
    wanted.dedup();
    if wanted.is_empty() {
        return Ok((of, HashMap::new()));
    }
    let said = sqlx::query!(
        r#"select p.id as "id!", p.version as "version!", p.settings as "settings!", i.png as "png?"
           from rmm_policies p left join rmm_policy_icons i on i.policy_id = p.id
           where p.id = any($1)"#,
        &wanted
    )
    .fetch_all(conn)
    .await?
    .into_iter()
    .map(|r| {
        let content = PolicyContent::from_json(PolicyKind::Communicator, r.settings);
        let Ok(PolicyContent::Communicator(settings)) = content else {
            return Err(Error::Corrupt("a Communicator policy's settings".into()));
        };
        let said = Said {
            version: r.version,
            settings,
            icon: r.png,
        };
        Ok((PolicyId::from_uuid(r.id), said))
    })
    .collect::<Result<_, Error>>()?;
    Ok((of, said))
}

/// Notes why a device shows no icon in the tray; empty: it does. Whether that
/// is news.
pub async fn set_tray_problem<'e>(
    ex: impl PgExecutor<'e>,
    device: DeviceId,
    problem: &str,
) -> Result<bool, Error> {
    let done = sqlx::query!(
        "update rmm_devices set tray_problem = $2 where id = $1 and tray_problem <> $2",
        device.as_uuid(),
        problem
    )
    .execute(ex)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// When each policy that has an icon of its own got it.
pub async fn icon_times<'e>(
    ex: impl PgExecutor<'e>,
) -> Result<HashMap<PolicyId, OffsetDateTime>, Error> {
    Ok(
        sqlx::query!("select policy_id, updated_at from rmm_policy_icons")
            .fetch_all(ex)
            .await?
            .into_iter()
            .map(|r| (PolicyId::from_uuid(r.policy_id), r.updated_at))
            .collect(),
    )
}

/// A policy's own icon, as a PNG.
pub async fn icon<'e>(ex: impl PgExecutor<'e>, id: PolicyId) -> Result<Option<Vec<u8>>, Error> {
    Ok(sqlx::query_scalar!(
        "select png from rmm_policy_icons where policy_id = $1",
        id.as_uuid()
    )
    .fetch_optional(ex)
    .await?)
}

/// Gives a policy, which the caller has locked, an icon of its own, or with
/// `None` Outpost's. The policy becomes a new version. Whether that changed
/// anything.
pub async fn set_icon(
    conn: &mut PgConnection,
    id: PolicyId,
    png: Option<&[u8]>,
) -> Result<bool, Error> {
    let done = match png {
        Some(png) => {
            sqlx::query!(
                "insert into rmm_policy_icons (policy_id, png) values ($1, $2)
                 on conflict (policy_id) do update set png = excluded.png, updated_at = now()
                 where rmm_policy_icons.png is distinct from excluded.png",
                id.as_uuid(),
                png
            )
            .execute(&mut *conn)
            .await?
        }
        None => {
            sqlx::query!(
                "delete from rmm_policy_icons where policy_id = $1",
                id.as_uuid()
            )
            .execute(&mut *conn)
            .await?
        }
    };
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    sqlx::query!(
        "update rmm_policies set version = nextval('rmm_policy_version_seq') where id = $1",
        id.as_uuid()
    )
    .execute(conn)
    .await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use model::{PackageId, PackageInput};
    use sqlx::PgPool;

    use super::*;
    use crate::{
        enrollment::tests::{enroll, facts, site},
        packages,
        policies::{self, Affected, tests::input},
    };

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn a_device_shows_what_its_sites_package_says(pool: PgPool) {
        let conn: &mut PgConnection = &mut pool.acquire().await.unwrap();
        let (acme, hq) = site(conn, "Acme", "HQ").await;
        let device = enroll(conn, acme, hq, 1, &facts("pc-1")).await;
        let (of, said) = of_devices(conn, &[device]).await.unwrap();
        assert_eq!((of[0].policy, said.len()), (None, 0));
        assert_eq!(
            (of[0].device_name(), &*of[0].company, &*of[0].site),
            ("pc-1", "Acme", "HQ")
        );

        let policy = policies::create(conn, &input("C", PolicyKind::Communicator)).await;
        let policy = policy.unwrap();
        let package = PackageInput {
            communicator: Some(policy.id),
            ..PackageInput::new("Full", "").unwrap()
        };
        let full = PackageId::new();
        packages::save(conn, full, &package).await.unwrap();
        packages::assign(conn, hq, Some(full)).await.unwrap();
        let changed = Affected::Policy(policy.id);
        assert_eq!(
            policies::affected(&mut *conn, changed).await.unwrap(),
            [device]
        );
        let shown = crate::devices::get(&mut *conn, device).await.unwrap();
        assert_eq!(shown.policy.communicator.unwrap().name, "C");

        assert!(set_icon(conn, policy.id, Some(b"one")).await.unwrap());
        assert!(!set_icon(conn, policy.id, Some(b"one")).await.unwrap());
        let (of, said) = of_devices(conn, &[device]).await.unwrap();
        assert_eq!(of[0].policy, Some(policy.id));
        let said = &said[&policy.id];
        assert_eq!(said.icon.as_deref(), Some(&b"one"[..]));
        assert!(said.version > policy.version);
        assert!(
            icon_times(&mut *conn)
                .await
                .unwrap()
                .contains_key(&policy.id)
        );

        for (problem, is_news) in [("No tray.", true), ("No tray.", false), ("", true)] {
            let done = set_tray_problem(&mut *conn, device, problem).await;
            assert_eq!(done.unwrap(), is_news);
            let shown = crate::devices::get(&mut *conn, device).await.unwrap();
            assert_eq!(shown.policy.tray_problem, problem);
        }

        assert!(set_icon(conn, policy.id, None).await.unwrap());
        assert!(!set_icon(conn, policy.id, None).await.unwrap());
        assert_eq!(icon(&mut *conn, policy.id).await.unwrap(), None);
    }
}
