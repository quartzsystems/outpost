// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Exclusions of updates and what they are assigned to. Changing one marks
//! the devices it is about, by triggers: see [`updates`](crate::updates).

use std::collections::HashMap;

use model::{
    CompanyId, DeviceGroupId, DeviceId, Exclusion, ExclusionId, ExclusionInput, ExclusionTarget,
    ExclusionTargetInput, SiteId, UserId,
};
use patching::Kb;
use sqlx::{PgConnection, PgExecutor};
use uuid::Uuid;

use crate::Error;

/// Every exclusion, or these, by name.
async fn read(conn: &mut PgConnection, ids: Option<&[Uuid]>) -> Result<Vec<Exclusion>, Error> {
    let mut targets: HashMap<Uuid, Vec<ExclusionTarget>> = HashMap::new();
    for t in sqlx::query!(
        r#"select t.exclusion_id, t.company_id, t.site_id, t.group_id, t.device_id,
                  coalesce(c.name, s.name, g.name,
                           nullif(d.friendly_name, ''), d.name) as "name!",
                  w.id as "in_id?", w.name as "in_name?"
           from rmm_update_exclusion_targets t
           left join companies c on c.id = t.company_id
           left join company_sites s on s.id = t.site_id
           left join rmm_groups g on g.id = t.group_id
           left join company_sites gs on gs.id = g.site_id
           left join rmm_devices d on d.id = t.device_id
           left join companies w
                on w.id = coalesce(c.id, s.company_id, g.company_id, gs.company_id, d.company_id)
           where ($1::uuid[] is null or t.exclusion_id = any($1))
             and c.archived_at is null and s.archived_at is null and d.archived_at is null
           order by t.company_id is null, t.site_id is null, t.group_id is null, 6, 7"#,
        ids
    )
    .fetch_all(&mut *conn)
    .await?
    {
        let target = match (t.company_id, t.site_id, t.group_id, t.device_id) {
            (Some(id), ..) => ExclusionTargetInput::Company(CompanyId::from_uuid(id)),
            (_, Some(id), ..) => ExclusionTargetInput::Site(SiteId::from_uuid(id)),
            (_, _, Some(id), _) => ExclusionTargetInput::Group(DeviceGroupId::from_uuid(id)),
            (.., Some(id)) => ExclusionTargetInput::Device(DeviceId::from_uuid(id)),
            _ => continue,
        };
        targets
            .entry(t.exclusion_id)
            .or_default()
            .push(ExclusionTarget {
                target,
                name: t.name,
                company: t.in_id.map(CompanyId::from_uuid).zip(t.in_name),
            });
    }
    Ok(sqlx::query!(
        r#"select x.id, x.short_id, x.name, x.note, x.kbs, x.everywhere, x.created_by,
                  btrim(u.first_name || ' ' || u.last_name) as "creator!", x.created_at,
                  x.updated_at
           from rmm_update_exclusions x join users u on u.id = x.created_by
           where $1::uuid[] is null or x.id = any($1)
           order by lower(x.name), x.id"#,
        ids
    )
    .fetch_all(conn)
    .await?
    .into_iter()
    .map(|r| Exclusion {
        id: ExclusionId::from_uuid(r.id),
        short_id: r.short_id,
        name: r.name,
        note: r.note,
        kbs: r.kbs.into_iter().map(Kb).collect(),
        everywhere: r.everywhere,
        targets: targets.remove(&r.id).unwrap_or_default(),
        created_by: (UserId::from_uuid(r.created_by), r.creator),
        created_at: r.created_at,
        updated_at: r.updated_at,
    })
    .collect())
}

/// Every exclusion, by name.
pub async fn list(conn: &mut PgConnection) -> Result<Vec<Exclusion>, Error> {
    read(conn, None).await
}

pub async fn get(conn: &mut PgConnection, id: ExclusionId) -> Result<Exclusion, Error> {
    read(conn, Some(&[id.as_uuid()]))
        .await?
        .pop()
        .ok_or(Error::NotFound)
}

/// [`get`], locking it until the transaction ends.
pub async fn get_for_update(conn: &mut PgConnection, id: ExclusionId) -> Result<Exclusion, Error> {
    sqlx::query!(
        "select id from rmm_update_exclusions where id = $1 for update",
        id.as_uuid()
    )
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(Error::NotFound)?;
    get(conn, id).await
}

/// Stores an exclusion, new or changed. A target that is not there is
/// `Invalid`. The caller holds [`device_groups::lock`](crate::device_groups::lock)
/// and asks [`exclusions_go_round`](crate::device_groups::exclusions_go_round)
/// after.
pub async fn save(
    conn: &mut PgConnection,
    id: ExclusionId,
    input: &ExclusionInput,
    by: UserId,
) -> Result<Exclusion, Error> {
    let kbs: Vec<i32> = input.kbs.iter().map(|kb| kb.0).collect();
    sqlx::query!(
        "insert into rmm_update_exclusions (id, name, note, kbs, everywhere, created_by)
         values ($1, $2, $3, $4, $5, $6)
         on conflict (id) do update set
             name = excluded.name, note = excluded.note, kbs = excluded.kbs,
             everywhere = excluded.everywhere",
        id.as_uuid(),
        input.name,
        input.note,
        &kbs,
        input.everywhere,
        by.as_uuid(),
    )
    .execute(&mut *conn)
    .await?;
    let (mut companies, mut sites, mut groups, mut devices) = (vec![], vec![], vec![], vec![]);
    for target in &input.targets {
        match target {
            ExclusionTargetInput::Company(id) => companies.push(id.as_uuid()),
            ExclusionTargetInput::Site(id) => sites.push(id.as_uuid()),
            ExclusionTargetInput::Group(id) => groups.push(id.as_uuid()),
            ExclusionTargetInput::Device(id) => devices.push(id.as_uuid()),
        }
    }
    sqlx::query!(
        "delete from rmm_update_exclusion_targets
         where exclusion_id = $1
           and not (coalesce(company_id = any($2), false) or coalesce(site_id = any($3), false)
                    or coalesce(group_id = any($4), false) or coalesce(device_id = any($5), false))",
        id.as_uuid(),
        &companies,
        &sites,
        &groups,
        &devices,
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "insert into rmm_update_exclusion_targets
             (exclusion_id, company_id, site_id, group_id, device_id)
         select $1::uuid, id, null::uuid, null::uuid, null::uuid from companies
         where id = any($2) and archived_at is null
         union all
         select $1, null, id, null, null from company_sites
         where id = any($3) and archived_at is null
         union all
         select $1, null, null, id, null from rmm_groups
         where id = any($4) and archived_at is null
         union all
         select $1, null, null, null, id from rmm_devices
         where id = any($5) and archived_at is null
         on conflict do nothing",
        id.as_uuid(),
        &companies,
        &sites,
        &groups,
        &devices,
    )
    .execute(&mut *conn)
    .await?;
    let saved = get(conn, id).await?;
    if saved.targets.len() != input.targets.len() {
        return Err(Error::Invalid("targets: some of them do not exist"));
    }
    Ok(saved)
}

pub async fn delete<'e>(ex: impl PgExecutor<'e>, id: ExclusionId) -> Result<(), Error> {
    sqlx::query!(
        "delete from rmm_update_exclusions where id = $1",
        id.as_uuid()
    )
    .execute(ex)
    .await?;
    Ok(())
}
