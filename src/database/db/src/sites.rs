// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A company's sites. One of them, the first, is the primary site.

use model::{Address, CompanyId, Site, SiteId};
use sqlx::{PgConnection, PgExecutor};

use crate::Error;

/// A site, with how many devices it has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiteRow {
    pub site: Site,
    pub device_count: i64,
}

/// The company's sites: the primary one first, then by name.
pub async fn list<'e>(ex: impl PgExecutor<'e>, company: CompanyId) -> Result<Vec<SiteRow>, Error> {
    let rows = sqlx::query!(
        r#"select s.id, s.is_primary, s.name, s.address_1, s.address_2, s.city, s.region,
                  s.postal_code, s.country,
                  (select count(*) from rmm_devices d
                   where d.site_id = s.id and d.archived_at is null) as "device_count!"
           from company_sites s
           where s.company_id = $1 and s.archived_at is null
           order by s.is_primary desc, lower(s.name), s.id"#,
        company.as_uuid(),
    )
    .fetch_all(ex)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| SiteRow {
            site: Site {
                id: SiteId::from_uuid(r.id),
                company_id: company,
                is_primary: r.is_primary,
                address: Address {
                    name: r.name,
                    address_1: r.address_1,
                    address_2: r.address_2,
                    city: r.city,
                    region: r.region,
                    postal_code: r.postal_code,
                    country: r.country,
                },
            },
            device_count: r.device_count,
        })
        .collect())
}

/// The company of a site that is not archived.
pub async fn company_of<'e>(
    ex: impl PgExecutor<'e>,
    id: SiteId,
) -> Result<Option<CompanyId>, Error> {
    Ok(sqlx::query_scalar!(
        "select company_id from company_sites where id = $1 and archived_at is null",
        id.as_uuid()
    )
    .fetch_optional(ex)
    .await?
    .map(CompanyId::from_uuid))
}

/// Locks the company's row, so that its sites change one at a time.
async fn lock(conn: &mut PgConnection, company: CompanyId) -> Result<(), Error> {
    sqlx::query!(
        "select id from companies where id = $1 for update",
        company.as_uuid()
    )
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(Error::NotFound)?;
    Ok(())
}

async fn find(conn: &mut PgConnection, company: CompanyId, id: SiteId) -> Result<SiteRow, Error> {
    list(&mut *conn, company)
        .await?
        .into_iter()
        .find(|s| s.site.id == id)
        .ok_or(Error::NotFound)
}

/// Adds a site; the company's first becomes its primary one.
pub async fn create(
    conn: &mut PgConnection,
    company: CompanyId,
    address: &Address,
) -> Result<Site, Error> {
    lock(conn, company).await?;
    let id = SiteId::new();
    sqlx::query!(
        r#"insert into company_sites
             (id, company_id, name, address_1, address_2, city, region, postal_code, country,
              is_primary)
           values ($1, $2, $3, $4, $5, $6, $7, $8, $9,
                   not exists (select 1 from company_sites
                               where company_id = $2 and is_primary and archived_at is null))"#,
        id.as_uuid(),
        company.as_uuid(),
        address.name,
        address.address_1,
        address.address_2,
        address.city,
        address.region,
        address.postal_code,
        address.country,
    )
    .execute(&mut *conn)
    .await?;
    Ok(find(conn, company, id).await?.site)
}

/// Changes a site's name and address; returns it as it was and as it is.
pub async fn update(
    conn: &mut PgConnection,
    company: CompanyId,
    id: SiteId,
    address: &Address,
) -> Result<(Site, Site), Error> {
    lock(conn, company).await?;
    let before = find(conn, company, id).await?.site;
    sqlx::query!(
        r#"update company_sites
           set name = $2, address_1 = $3, address_2 = $4, city = $5, region = $6,
               postal_code = $7, country = $8
           where id = $1"#,
        id.as_uuid(),
        address.name,
        address.address_1,
        address.address_2,
        address.city,
        address.region,
        address.postal_code,
        address.country,
    )
    .execute(&mut *conn)
    .await?;
    let after = Site {
        address: address.clone(),
        ..before.clone()
    };
    Ok((before, after))
}

/// Deletes (archives) a site and revokes its enrollment tokens. One that
/// still has devices is `Conflict`. The oldest of the others becomes primary
/// if this one was.
pub async fn archive(
    conn: &mut PgConnection,
    company: CompanyId,
    id: SiteId,
) -> Result<Site, Error> {
    lock(conn, company).await?;
    // Waits for devices being enrolled into it or moved to it.
    sqlx::query!(
        "select id from company_sites where id = $1 for update",
        id.as_uuid()
    )
    .fetch_optional(&mut *conn)
    .await?;
    sqlx::query!(
        "update rmm_enrollment_tokens set revoked_at = now()
         where site_id = $1 and revoked_at is null",
        id.as_uuid()
    )
    .execute(&mut *conn)
    .await?;
    let row = find(conn, company, id).await?;
    if row.device_count > 0 {
        return Err(Error::Conflict("the site still has devices"));
    }
    sqlx::query!(
        "update company_sites set archived_at = now() where id = $1",
        id.as_uuid()
    )
    .execute(&mut *conn)
    .await?;
    if row.site.is_primary {
        sqlx::query!(
            "update company_sites set is_primary = true
             where id = (select id from company_sites
                         where company_id = $1 and archived_at is null
                         order by created_at, id limit 1)",
            company.as_uuid()
        )
        .execute(&mut *conn)
        .await?;
    }
    Ok(row.site)
}
