// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Policies, where they are assigned, and which one applies to a device.

use model::{
    CompanyId, DeviceId, Policy, PolicyId, PolicyInput, PolicySettings, PolicySource, SiteId,
};
use sqlx::{PgConnection, PgExecutor};
use uuid::Uuid;

use crate::{Error, devices::stored};

fn settings(value: serde_json::Value) -> Result<PolicySettings, Error> {
    serde_json::from_value(value).map_err(|e| Error::Corrupt(format!("policy: {e}")))
}

fn json(settings: &PolicySettings) -> Result<serde_json::Value, Error> {
    serde_json::to_value(settings).map_err(|e| Error::Corrupt(e.to_string()))
}

macro_rules! to_policy {
    ($r:expr) => {
        Policy {
            id: PolicyId::from_uuid($r.id),
            short_id: $r.short_id,
            name: $r.name,
            description: $r.description,
            settings: settings($r.settings)?,
            version: $r.version,
            is_default: $r.is_default,
            is_built_in: $r.is_built_in,
            created_at: $r.created_at,
            updated_at: $r.updated_at,
        }
    };
}

/// How many companies, sites and devices a policy is assigned to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Usage {
    pub companies: i64,
    pub sites: i64,
    pub devices: i64,
}

impl Usage {
    pub fn is_none(self) -> bool {
        self == Self::default()
    }
}

fn uuids(only: Option<&[CompanyId]>) -> Option<Vec<Uuid>> {
    only.map(|o| o.iter().map(CompanyId::as_uuid).collect())
}

/// Every policy by name, with its use within the companies of `only`.
pub async fn list(
    conn: &mut PgConnection,
    only: Option<&[CompanyId]>,
) -> Result<Vec<(Policy, Usage)>, Error> {
    let only = uuids(only);
    sqlx::query!(
        r#"select p.id, p.short_id, p.name, p.description, p.settings, p.version, p.is_default,
                  p.is_built_in, p.created_at, p.updated_at,
                  (select count(*) from rmm_policy_assignments a
                   join companies c on c.id = a.company_id and c.archived_at is null
                   where a.policy_id = p.id and ($1::uuid[] is null or c.id = any($1)))
                      as "companies!",
                  (select count(*) from rmm_policy_assignments a
                   join company_sites s on s.id = a.site_id and s.archived_at is null
                   join companies c on c.id = s.company_id and c.archived_at is null
                   where a.policy_id = p.id and ($1::uuid[] is null or c.id = any($1)))
                      as "sites!",
                  (select count(*) from rmm_policy_assignments a
                   join rmm_devices d on d.id = a.device_id and d.archived_at is null
                   join companies c on c.id = d.company_id and c.archived_at is null
                   where a.policy_id = p.id and ($1::uuid[] is null or c.id = any($1)))
                      as "devices!"
           from rmm_policies p
           where p.archived_at is null
           order by lower(p.name), p.id"#,
        only.as_deref(),
    )
    .fetch_all(conn)
    .await?
    .into_iter()
    .map(|r| {
        let usage = Usage {
            companies: r.companies,
            sites: r.sites,
            devices: r.devices,
        };
        Ok((to_policy!(r), usage))
    })
    .collect()
}

pub async fn get<'e>(ex: impl PgExecutor<'e>, id: PolicyId) -> Result<Policy, Error> {
    let r = sqlx::query!(
        "select id, short_id, name, description, settings, version, is_default, is_built_in,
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
        "insert into rmm_policies (id, name, description, settings) values ($1, $2, $3, $4)",
        id.as_uuid(),
        new.name,
        new.description,
        json(&new.settings)?,
    )
    .execute(&mut *conn)
    .await
    .map_err(name_taken)?;
    get(conn, id).await
}

/// Replaces a policy's name, description and settings, as a new version.
pub async fn update(
    conn: &mut PgConnection,
    id: PolicyId,
    new: &PolicyInput,
) -> Result<Policy, Error> {
    sqlx::query!(
        "update rmm_policies set name = $2, description = $3, settings = $4,
                version = nextval('rmm_policy_version_seq')
         where id = $1",
        id.as_uuid(),
        new.name,
        new.description,
        json(&new.settings)?,
    )
    .execute(&mut *conn)
    .await
    .map_err(name_taken)?;
    get(conn, id).await
}

/// Makes this policy, which the caller has locked, the instance's default.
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

/// Where a policy, which the caller has locked, is in use anywhere.
pub async fn usage(conn: &mut PgConnection, id: PolicyId) -> Result<Usage, Error> {
    let r = sqlx::query!(
        r#"select count(c.id) as "companies!", count(s.id) as "sites!", count(d.id) as "devices!"
           from rmm_policy_assignments a
           left join companies c on c.id = a.company_id and c.archived_at is null
           left join company_sites s on s.id = a.site_id and s.archived_at is null
           left join rmm_devices d on d.id = a.device_id and d.archived_at is null
           where a.policy_id = $1"#,
        id.as_uuid()
    )
    .fetch_one(conn)
    .await?;
    Ok(Usage {
        companies: r.companies,
        sites: r.sites,
        devices: r.devices,
    })
}

/// Deletes (archives) a policy that is not in use. What is archived itself no
/// longer uses it, and goes back to inheriting.
pub async fn archive(conn: &mut PgConnection, id: PolicyId) -> Result<(), Error> {
    sqlx::query!(
        "delete from rmm_policy_assignments where policy_id = $1",
        id.as_uuid()
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "update rmm_policies set archived_at = now() where id = $1",
        id.as_uuid()
    )
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// What a policy is assigned to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Company(CompanyId),
    Site(SiteId),
    Device(DeviceId),
}

impl Target {
    fn ids(self) -> (Option<Uuid>, Option<Uuid>, Option<Uuid>) {
        match self {
            Self::Company(id) => (Some(id.as_uuid()), None, None),
            Self::Site(id) => (None, Some(id.as_uuid()), None),
            Self::Device(id) => (None, None, Some(id.as_uuid())),
        }
    }
}

/// The policy assigned to exactly this, if one is.
pub async fn assigned<'e>(
    ex: impl PgExecutor<'e>,
    target: Target,
) -> Result<Option<(PolicyId, String)>, Error> {
    let (company, site, device) = target.ids();
    Ok(sqlx::query!(
        "select p.id, p.name from rmm_policy_assignments a
         join rmm_policies p on p.id = a.policy_id
         where a.company_id = $1 or a.site_id = $2 or a.device_id = $3",
        company,
        site,
        device,
    )
    .fetch_optional(ex)
    .await?
    .map(|r| (PolicyId::from_uuid(r.id), r.name)))
}

/// Assigns a policy, or with `None` has the target inherit again.
pub async fn assign(
    conn: &mut PgConnection,
    target: Target,
    policy: Option<PolicyId>,
) -> Result<(), Error> {
    let (company, site, device) = target.ids();
    sqlx::query!(
        "delete from rmm_policy_assignments
         where company_id = $1 or site_id = $2 or device_id = $3",
        company,
        site,
        device,
    )
    .execute(&mut *conn)
    .await?;
    let Some(policy) = policy else { return Ok(()) };
    // Locked, so that it cannot be deleted meanwhile.
    sqlx::query!(
        "select id from rmm_policies where id = $1 and archived_at is null for share",
        policy.as_uuid()
    )
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(Error::Invalid("unknown policy"))?;
    // Someone else may have assigned one since the delete.
    let done = sqlx::query!(
        "insert into rmm_policy_assignments (id, policy_id, company_id, site_id, device_id)
         values ($1, $2, $3, $4, $5) on conflict do nothing",
        Uuid::now_v7(),
        policy.as_uuid(),
        company,
        site,
        device,
    )
    .execute(&mut *conn)
    .await?;
    if done.rows_affected() == 0 {
        return Err(Error::Conflict("the policy was changed at the same time"));
    }
    Ok(())
}

/// One place a policy is assigned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assignment {
    pub target: Target,
    /// Of the company, the site or the device.
    pub name: String,
    pub company_id: CompanyId,
    pub company_short_id: i64,
    pub company_name: String,
    pub device_short_id: Option<i64>,
}

/// Where a policy is assigned within the companies of `only`: companies, then
/// sites, then devices.
pub async fn assignments<'e>(
    ex: impl PgExecutor<'e>,
    id: PolicyId,
    only: Option<&[CompanyId]>,
) -> Result<Vec<Assignment>, Error> {
    let only = uuids(only);
    Ok(sqlx::query!(
        r#"select a.site_id, a.device_id, d.short_id as "device_short_id?",
                  coalesce(d.friendly_name, s.name, c.name) as "name!",
                  c.id as company_id, c.short_id as company_short_id, c.name as company_name
           from rmm_policy_assignments a
           left join rmm_devices d on d.id = a.device_id
           left join company_sites s on s.id = a.site_id
           join companies c on c.id = coalesce(a.company_id, s.company_id, d.company_id)
           where a.policy_id = $1 and c.archived_at is null and s.archived_at is null
             and d.archived_at is null and ($2::uuid[] is null or c.id = any($2))
           order by a.device_id is not null, a.site_id is not null, lower(c.name),
                    lower(coalesce(d.friendly_name, s.name)), a.id"#,
        id.as_uuid(),
        only.as_deref(),
    )
    .fetch_all(ex)
    .await?
    .into_iter()
    .map(|r| Assignment {
        target: match (r.site_id, r.device_id) {
            (_, Some(id)) => Target::Device(DeviceId::from_uuid(id)),
            (Some(id), None) => Target::Site(SiteId::from_uuid(id)),
            (None, None) => Target::Company(CompanyId::from_uuid(r.company_id)),
        },
        name: r.name,
        company_id: CompanyId::from_uuid(r.company_id),
        company_short_id: r.company_short_id,
        company_name: r.company_name,
        device_short_id: r.device_short_id,
    })
    .collect())
}

/// A site's or company's policy: which applies, and from where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inherited {
    /// The site; `None` for the company itself.
    pub site: Option<SiteId>,
    pub policy_id: PolicyId,
    pub policy_short_id: i64,
    pub policy_name: String,
    pub source: PolicySource,
}

/// The policies of a company and of each of its sites.
pub async fn of_company<'e>(
    ex: impl PgExecutor<'e>,
    company: CompanyId,
) -> Result<Vec<Inherited>, Error> {
    sqlx::query!(
        r#"select t.site_id, p.id, p.short_id, p.name,
                  case when of_site.id is not null then 'site'
                       when of_company.id is not null then 'company'
                       else 'default' end as "source!"
           from (select null::uuid as site_id
                 union all
                 select id from company_sites where company_id = $1 and archived_at is null) t
           left join rmm_policy_assignments of_site on of_site.site_id = t.site_id
           left join rmm_policy_assignments of_company on of_company.company_id = $1
           left join rmm_policies usual on usual.is_default
           join rmm_policies p on p.id = coalesce(of_site.policy_id, of_company.policy_id, usual.id)"#,
        company.as_uuid(),
    )
    .fetch_all(ex)
    .await?
    .into_iter()
    .map(|r| {
        Ok(Inherited {
            site: r.site_id.map(SiteId::from_uuid),
            policy_id: PolicyId::from_uuid(r.id),
            policy_short_id: r.short_id,
            policy_name: r.name,
            source: stored(&r.source)?,
        })
    })
    .collect()
}

/// Whose devices' policies may have changed.
#[derive(Debug, Clone, Copy)]
pub enum Affected {
    /// The policy itself was edited, or became or ceased to be the default.
    Policy(PolicyId),
    Target(Target),
    /// Everything that inherits from the instance.
    Default,
}

/// The devices whose policy may have changed, that are not archived.
pub async fn affected<'e>(
    ex: impl PgExecutor<'e>,
    change: Affected,
) -> Result<Vec<DeviceId>, Error> {
    let (company, site, device) = match change {
        Affected::Target(t) => t.ids(),
        _ => (None, None, None),
    };
    let policy = match change {
        Affected::Policy(id) => Some(id.as_uuid()),
        _ => None,
    };
    Ok(sqlx::query_scalar!(
        r#"select d.id from rmm_devices d
           join rmm_device_policies e on e.device_id = d.id
           where d.archived_at is null
             and (e.policy_id = $1 or d.company_id = $2 or d.site_id = $3 or d.id = $4
                  or ($5 and e.source = 'default'))"#,
        policy,
        company,
        site,
        device,
        matches!(change, Affected::Default),
    )
    .fetch_all(ex)
    .await?
    .into_iter()
    .map(DeviceId::from_uuid)
    .collect())
}

/// Which policy applies to each of these devices, and the policies themselves.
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
        "select id, short_id, name, description, settings, version, is_default, is_built_in,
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
mod tests {
    #![allow(clippy::unwrap_used)]

    use model::{Check, CheckKind, Severity};
    use sqlx::PgPool;

    use super::*;
    use crate::enrollment::tests::{enroll, facts, site};

    fn input(name: &str) -> PolicyInput {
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
        let settings = PolicySettings::new(
            checks,
            true,
            model::PolicyFeatures {
                remote_access: false,
                patching: false,
                scripts: true,
                terminal: true,
            },
        )
        .unwrap();
        PolicyInput::new(name, "", settings).unwrap()
    }

    async fn applies(conn: &mut PgConnection, device: DeviceId) -> (String, PolicySource) {
        let p = crate::devices::get(&mut *conn, device)
            .await
            .unwrap()
            .policy;
        (p.name, p.source)
    }

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn the_default_policy_is_there(pool: PgPool) {
        let conn: &mut PgConnection = &mut pool.acquire().await.unwrap();
        let all = list(conn, None).await.unwrap();
        assert_eq!(all.len(), 1);
        let (p, usage) = &all[0];
        assert!(p.is_default && p.is_built_in && usage.is_none());
        let s = &p.settings;
        assert!(s.remote_access && !s.patching && s.email);
        // As the model would have written it itself.
        let again = PolicySettings::new(
            s.checks.clone(),
            true,
            model::PolicyFeatures {
                remote_access: true,
                patching: false,
                scripts: true,
                terminal: true,
            },
        )
        .unwrap();
        assert_eq!(&again, s);
        assert_eq!(s.enabled().count(), 5);
    }

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn the_nearest_policy_applies_and_clearing_falls_back(pool: PgPool) {
        let conn: &mut PgConnection = &mut pool.acquire().await.unwrap();
        let (acme, hq) = site(conn, "Acme", "HQ").await;
        let device = enroll(conn, acme, hq, 1, &facts("a")).await;
        let default = ("Default".to_owned(), PolicySource::Default);
        assert_eq!(applies(conn, device).await, default);

        let mut ids = Vec::new();
        for name in ["C", "S", "D"] {
            ids.push(create(conn, &input(name)).await.unwrap().id);
        }
        let steps = [
            (Target::Company(acme), PolicySource::Company),
            (Target::Site(hq), PolicySource::Site),
            (Target::Device(device), PolicySource::Device),
        ];
        for ((target, source), (id, name)) in steps.iter().zip(ids.iter().zip(["C", "S", "D"])) {
            assign(conn, *target, Some(*id)).await.unwrap();
            assert_eq!(applies(conn, device).await, (name.to_owned(), *source));
        }
        assert_eq!(
            affected(&mut *conn, Affected::Policy(ids[2]))
                .await
                .unwrap(),
            [device]
        );
        assert_eq!(affected(&mut *conn, Affected::Default).await.unwrap(), []);
        let of = of_company(&mut *conn, acme).await.unwrap();
        assert_eq!(
            of.iter().map(|i| (i.site, i.source)).collect::<Vec<_>>(),
            [
                (None, PolicySource::Company),
                (Some(hq), PolicySource::Site)
            ]
        );
        for (target, name) in [
            (steps[2].0, "S"),
            (steps[1].0, "C"),
            (steps[0].0, "Default"),
        ] {
            assign(conn, target, None).await.unwrap();
            assert_eq!(applies(conn, device).await.0, name);
        }

        // Another default.
        set_default(conn, ids[0]).await.unwrap();
        assert_eq!(
            applies(conn, device).await,
            ("C".to_owned(), PolicySource::Default)
        );
    }

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn versions_grow_names_are_unique_and_use_is_counted(pool: PgPool) {
        let conn: &mut PgConnection = &mut pool.acquire().await.unwrap();
        let (acme, hq) = site(conn, "Acme", "HQ").await;
        let (globex, _) = site(conn, "Globex", "Main").await;
        let a = create(conn, &input("A")).await.unwrap();
        let b = create(conn, &input("B")).await.unwrap();
        assert!(b.version > a.version);
        let a2 = update(conn, a.id, &input("A2")).await.unwrap();
        assert!(a2.version > b.version);

        assign(conn, Target::Site(hq), Some(a.id)).await.unwrap();
        assign(conn, Target::Company(globex), Some(a.id))
            .await
            .unwrap();
        let all = usage(conn, a.id).await.unwrap();
        assert_eq!((all.companies, all.sites, all.devices), (1, 1, 0));
        // Someone who sees only Acme is told of Acme's.
        let seen = list(conn, Some(&[acme])).await.unwrap();
        let (_, u) = seen.iter().find(|(p, _)| p.id == a.id).unwrap();
        assert_eq!((u.companies, u.sites), (0, 1));
        let places = assignments(&mut *conn, a.id, None).await.unwrap();
        assert_eq!(places[0].target, Target::Company(globex));
        assert_eq!((places[1].name.as_str(), places.len()), ("HQ", 2));

        archive(conn, b.id).await.unwrap();
        assert!(matches!(get(&mut *conn, b.id).await, Err(Error::NotFound)));
        assert!(matches!(
            assign(conn, Target::Site(hq), Some(b.id)).await,
            Err(Error::Invalid(_))
        ));
        // The name is free again; one in use is not.
        create(conn, &input("b")).await.unwrap();
        assert!(matches!(
            create(conn, &input("a2")).await,
            Err(Error::Conflict(_))
        ));
    }
}
