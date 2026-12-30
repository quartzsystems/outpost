// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Client companies, their logos and primary sites.

use model::{
    Address, Avatar, Company, CompanyId, ImageFormat, NewCompany, OffsetDateTime, Site, SiteId,
};
use sqlx::{PgConnection, PgExecutor};
use uuid::Uuid;

use crate::Error;

/// Builds an [`Company`] from a query record with its columns.
macro_rules! to_company {
    ($r:expr) => {
        Company {
            id: CompanyId::from_uuid($r.id),
            short_id: $r.short_id,
            name: $r.name,
            short_name: $r.short_name,
            description: $r.description,
            logo_updated_at: $r.logo_updated_at,
            created_at: $r.created_at,
            updated_at: $r.updated_at,
            archived_at: $r.archived_at,
        }
    };
}

/// A company, with how many sites and devices it has, archived ones left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompanyRow {
    pub company: Company,
    pub site_count: i64,
    pub device_count: i64,
}

macro_rules! to_row {
    ($r:expr) => {
        CompanyRow {
            site_count: $r.site_count,
            device_count: $r.device_count,
            company: to_company!($r),
        }
    };
}

pub async fn create(conn: &mut PgConnection, new: &NewCompany) -> Result<Company, Error> {
    let id = CompanyId::new();
    sqlx::query!(
        "insert into companies (id, name, short_name, description) values ($1, $2, $3, $4)",
        id.as_uuid(),
        new.name,
        new.short_name,
        new.description,
    )
    .execute(&mut *conn)
    .await?;
    get(conn, id).await
}

pub async fn get<'e>(ex: impl PgExecutor<'e>, id: CompanyId) -> Result<Company, Error> {
    let r = sqlx::query!(
        r#"select o.id, o.short_id, o.name, o.short_name, o.description,
                  l.updated_at as "logo_updated_at?", o.created_at, o.updated_at, o.archived_at
           from companies o
           left join company_logos l on l.company_id = o.id
           where o.id = $1"#,
        id.as_uuid(),
    )
    .fetch_optional(ex)
    .await?
    .ok_or(Error::NotFound)?;
    Ok(to_company!(r))
}

/// Like [`get`], but locks the row until the transaction ends.
pub async fn get_for_update<'e>(ex: impl PgExecutor<'e>, id: CompanyId) -> Result<Company, Error> {
    let r = sqlx::query!(
        r#"select o.id, o.short_id, o.name, o.short_name, o.description,
                  l.updated_at as "logo_updated_at?", o.created_at, o.updated_at, o.archived_at
           from companies o
           left join company_logos l on l.company_id = o.id
           where o.id = $1
           for update of o"#,
        id.as_uuid(),
    )
    .fetch_optional(ex)
    .await?
    .ok_or(Error::NotFound)?;
    Ok(to_company!(r))
}

/// The id of the company with this short id.
pub async fn id_for_short_id<'e>(
    ex: impl PgExecutor<'e>,
    short_id: i64,
) -> Result<CompanyId, Error> {
    let r = sqlx::query!("select id from companies where short_id = $1", short_id)
        .fetch_optional(ex)
        .await?
        .ok_or(Error::NotFound)?;
    Ok(CompanyId::from_uuid(r.id))
}

/// One company as it is in a list.
pub async fn row<'e>(ex: impl PgExecutor<'e>, id: CompanyId) -> Result<CompanyRow, Error> {
    let r = sqlx::query!(
        r#"select o.id, o.short_id, o.name, o.short_name, o.description,
                  l.updated_at as "logo_updated_at?", o.created_at, o.updated_at, o.archived_at,
                  (select count(*) from company_sites s
                   where s.company_id = o.id and s.archived_at is null) as "site_count!",
                  (select count(*) from rmm_devices d
                   where d.company_id = o.id and d.archived_at is null) as "device_count!"
           from companies o
           left join company_logos l on l.company_id = o.id
           where o.id = $1"#,
        id.as_uuid(),
    )
    .fetch_optional(ex)
    .await?
    .ok_or(Error::NotFound)?;
    Ok(to_row!(r))
}

/// The column a list is sorted by. Ties go by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sort {
    #[default]
    Name,
    Sites,
    Devices,
    Created,
    Updated,
}

impl Sort {
    fn as_str(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Sites => "sites",
            Self::Devices => "devices",
            Self::Created => "created",
            Self::Updated => "updated",
        }
    }
}

/// What to list: a page of companies.
#[derive(Debug, Clone)]
pub struct ListQuery<'a> {
    /// Only these companies; `None` for all of them.
    pub only: Option<&'a [CompanyId]>,
    /// Words that must each appear in the name or short name.
    pub search: &'a str,
    pub sort: Sort,
    pub descending: bool,
    pub include_archived: bool,
    pub offset: i64,
    pub limit: i64,
}

/// A page of companies, with how many match the search and how many there
/// are without it.
#[derive(Debug, Clone)]
pub struct ListPage {
    pub rows: Vec<CompanyRow>,
    pub matching: i64,
    pub total: i64,
}

/// Whether there is such a company, and it is not archived.
pub async fn is_active<'e>(ex: impl PgExecutor<'e>, id: CompanyId) -> Result<bool, Error> {
    Ok(sqlx::query_scalar!(
        "select id from companies where id = $1 and archived_at is null",
        id.as_uuid()
    )
    .fetch_optional(ex)
    .await?
    .is_some())
}

/// `%word%` patterns for ILIKE, with the wildcards in the words escaped.
pub(crate) fn patterns(search: &str) -> Vec<String> {
    search
        .split_whitespace()
        .map(|w| {
            let escaped = w
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            format!("%{escaped}%")
        })
        .collect()
}

pub async fn list(conn: &mut PgConnection, q: &ListQuery<'_>) -> Result<ListPage, Error> {
    let only: Option<Vec<Uuid>> = q.only.map(|o| o.iter().map(|id| id.as_uuid()).collect());
    let words = patterns(q.search);
    let rows = sqlx::query!(
        r#"with o as (
             select o.id, o.short_id, o.name, o.short_name, o.description,
                    l.updated_at as logo_updated_at, o.created_at, o.updated_at, o.archived_at,
                    (select count(*) from company_sites s
                     where s.company_id = o.id and s.archived_at is null) as site_count,
                    (select count(*) from rmm_devices d
                     where d.company_id = o.id and d.archived_at is null) as device_count
             from companies o
             left join company_logos l on l.company_id = o.id
             where ($1 or o.archived_at is null)
               and ($2::uuid[] is null or o.id = any($2))
               and not exists (
                   select 1 from unnest($3::text[]) w
                   where not (o.name ilike w or coalesce(o.short_name, '') ilike w)))
           select id as "id!", short_id as "short_id!", name as "name!", short_name as "short_name?",
                  description as "description!", logo_updated_at as "logo_updated_at?",
                  created_at as "created_at!",
                  updated_at as "updated_at!", archived_at as "archived_at?", site_count as "site_count!",
                  device_count as "device_count!"
           from o
           order by
             case when $5 then null when $4 = 'sites' then site_count
                  when $4 = 'devices' then device_count end asc,
             case when not $5 then null when $4 = 'sites' then site_count
                  when $4 = 'devices' then device_count end desc,
             case when $5 then null when $4 = 'created' then created_at
                  when $4 = 'updated' then updated_at end asc,
             case when not $5 then null when $4 = 'created' then created_at
                  when $4 = 'updated' then updated_at end desc,
             case when $5 and $4 = 'name' then lower(name) end desc,
             lower(name) asc,
             id
           offset $6 limit $7"#,
        q.include_archived,
        only.as_deref(),
        &words,
        q.sort.as_str(),
        q.descending,
        q.offset,
        q.limit,
    )
    .fetch_all(&mut *conn)
    .await?;

    let counts = sqlx::query!(
        r#"select count(*) as "total!",
                  count(*) filter (where not exists (
                      select 1 from unnest($3::text[]) w
                      where not (o.name ilike w or coalesce(o.short_name, '') ilike w)
                  )) as "matching!"
           from companies o
           where ($1 or o.archived_at is null)
             and ($2::uuid[] is null or o.id = any($2))"#,
        q.include_archived,
        only.as_deref(),
        &words,
    )
    .fetch_one(&mut *conn)
    .await?;

    Ok(ListPage {
        rows: rows.into_iter().map(|r| to_row!(r)).collect(),
        matching: counts.matching,
        total: counts.total,
    })
}

/// Adds a new company to every group that takes new companies
/// automatically.
pub async fn add_to_auto_groups<'e>(ex: impl PgExecutor<'e>, id: CompanyId) -> Result<(), Error> {
    sqlx::query!(
        "insert into group_companies (group_id, company_id)
         select id, $1 from groups where auto_add_companies",
        id.as_uuid(),
    )
    .execute(ex)
    .await?;
    Ok(())
}

/// Stores the editable fields of `company`.
pub async fn update(conn: &mut PgConnection, company: &Company) -> Result<Company, Error> {
    let done = sqlx::query!(
        "update companies set name = $2, short_name = $3, description = $4 where id = $1",
        company.id.as_uuid(),
        company.name,
        company.short_name,
        company.description,
    )
    .execute(&mut *conn)
    .await?;
    if done.rows_affected() == 0 {
        return Err(Error::NotFound);
    }
    get(conn, company.id).await
}

/// Marks a company archived. Archived companies are kept forever.
pub async fn archive(conn: &mut PgConnection, id: CompanyId) -> Result<Company, Error> {
    let done = sqlx::query!(
        "update companies set archived_at = now() where id = $1 and archived_at is null",
        id.as_uuid(),
    )
    .execute(&mut *conn)
    .await?;
    if done.rows_affected() == 0 {
        return Err(Error::Conflict("the company is already archived"));
    }
    get(conn, id).await
}

// Logos.

/// A stored logo.
#[derive(Debug, Clone)]
pub struct StoredLogo {
    pub format: ImageFormat,
    pub data: Vec<u8>,
}

pub async fn logo<'e>(ex: impl PgExecutor<'e>, id: CompanyId) -> Result<Option<StoredLogo>, Error> {
    let row = sqlx::query!(
        "select content_type, data from company_logos where company_id = $1",
        id.as_uuid(),
    )
    .fetch_optional(ex)
    .await?;
    row.map(|r| {
        Ok(StoredLogo {
            format: ImageFormat::from_content_type(&r.content_type)
                .ok_or_else(|| Error::Corrupt(format!("logo type {}", r.content_type)))?,
            data: r.data,
        })
    })
    .transpose()
}

/// Sets or replaces the logo and returns when it was set. A logo follows the
/// rules of a profile picture. The company counts as updated.
pub async fn set_logo<'e>(
    ex: impl PgExecutor<'e>,
    id: CompanyId,
    logo: &Avatar,
) -> Result<OffsetDateTime, Error> {
    let row = sqlx::query!(
        r#"with company as (update companies set updated_at = now() where id = $1)
           insert into company_logos (company_id, content_type, data)
           values ($1, $2, $3)
           on conflict (company_id) do update
               set content_type = excluded.content_type,
                   data = excluded.data,
                   updated_at = greatest(now(), company_logos.updated_at + interval '1 millisecond')
           returning updated_at"#,
        id.as_uuid(),
        logo.format().content_type(),
        logo.data(),
    )
    .fetch_one(ex)
    .await?;
    Ok(row.updated_at)
}

/// Removes the logo. Returns whether there was one; if so, the company counts
/// as updated.
pub async fn remove_logo<'e>(ex: impl PgExecutor<'e>, id: CompanyId) -> Result<bool, Error> {
    let done = sqlx::query!(
        "with gone as (delete from company_logos where company_id = $1 returning company_id)
         update companies set updated_at = now() where id = (select company_id from gone)",
        id.as_uuid()
    )
    .execute(ex)
    .await?;
    Ok(done.rows_affected() > 0)
}

// Sites.

/// The company's primary site, if it has one.
pub async fn primary_site<'e>(
    ex: impl PgExecutor<'e>,
    id: CompanyId,
) -> Result<Option<Site>, Error> {
    let row = sqlx::query!(
        r#"select id, name, address_1, address_2, city, region, postal_code, country
           from company_sites
           where company_id = $1 and is_primary and archived_at is null"#,
        id.as_uuid(),
    )
    .fetch_optional(ex)
    .await?;
    Ok(row.map(|r| Site {
        id: SiteId::from_uuid(r.id),
        company_id: id,
        is_primary: true,
        address: Address {
            name: r.name,
            address_1: r.address_1,
            address_2: r.address_2,
            city: r.city,
            region: r.region,
            postal_code: r.postal_code,
            country: r.country,
        },
    }))
}

/// Sets the primary site's address, creating the site if the
/// company has none.
pub async fn set_primary_site(
    conn: &mut PgConnection,
    id: CompanyId,
    address: &Address,
) -> Result<Site, Error> {
    let existing = primary_site(&mut *conn, id).await?;
    let site_id = match existing {
        Some(l) => {
            sqlx::query!(
                r#"update company_sites
                   set name = $2, address_1 = $3, address_2 = $4, city = $5, region = $6,
                       postal_code = $7, country = $8
                   where id = $1"#,
                l.id.as_uuid(),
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
            l.id
        }
        None => {
            let new = SiteId::new();
            sqlx::query!(
                r#"insert into company_sites
                     (id, company_id, name, address_1, address_2, city, region,
                      postal_code, country, is_primary)
                   values ($1, $2, $3, $4, $5, $6, $7, $8, $9, true)"#,
                new.as_uuid(),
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
            new
        }
    };
    Ok(Site {
        id: site_id,
        company_id: id,
        is_primary: true,
        address: address.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use model::AddressInput;
    use sqlx::PgPool;

    async fn company(conn: &mut PgConnection, name: &str) -> Company {
        create(conn, &NewCompany::new(name, None).unwrap())
            .await
            .unwrap()
    }

    fn query<'a>() -> ListQuery<'a> {
        ListQuery {
            only: None,
            search: "",
            sort: Sort::Name,
            descending: false,
            include_archived: false,
            offset: 0,
            limit: 50,
        }
    }

    fn names(page: &ListPage) -> Vec<&str> {
        page.rows.iter().map(|r| r.company.name.as_str()).collect()
    }

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn crud_and_archive(pool: PgPool) {
        let conn = &mut pool.acquire().await.unwrap();
        let company = create(conn, &NewCompany::new("Acme", Some("AC")).unwrap())
            .await
            .unwrap();
        assert_eq!(get(&pool, company.id).await.unwrap(), company);
        assert!(company.short_id >= 100_000_000);
        assert_eq!(
            id_for_short_id(&pool, company.short_id).await.unwrap(),
            company.id
        );

        let mut next = company.clone();
        next.name = "Acme Ltd".into();
        let updated = update(conn, &next).await.unwrap();
        assert_eq!(updated.name, "Acme Ltd");
        assert!(updated.updated_at >= company.updated_at);

        let archived = archive(conn, company.id).await.unwrap();
        assert!(archived.is_archived());
        assert!(matches!(
            archive(conn, company.id).await,
            Err(Error::Conflict(_))
        ));
        assert!(matches!(
            get(&pool, CompanyId::new()).await,
            Err(Error::NotFound)
        ));
    }

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn list_searches_sorts_and_counts(pool: PgPool) {
        let conn = &mut pool.acquire().await.unwrap();
        let globex = company(conn, "Globex").await;
        let acme = company(conn, "acme").await;
        company(conn, "Initech 100%").await;
        let gone = company(conn, "Umbrella").await;
        archive(conn, gone.id).await.unwrap();
        let address = Address::new(AddressInput {
            name: "HQ",
            address_1: "1 Main St",
            ..AddressInput::default()
        })
        .unwrap();
        set_primary_site(conn, globex.id, &address).await.unwrap();

        let page = list(conn, &query()).await.unwrap();
        assert_eq!(names(&page), ["acme", "Globex", "Initech 100%"]);
        assert_eq!((page.matching, page.total), (3, 3));
        let counts = |r: &CompanyRow| (r.site_count, r.device_count);
        assert_eq!(
            page.rows.iter().map(counts).collect::<Vec<_>>(),
            [(0, 0), (1, 0), (0, 0)]
        );
        assert_eq!(row(&pool, globex.id).await.unwrap(), page.rows[1]);

        let page = list(
            conn,
            &ListQuery {
                descending: true,
                ..query()
            },
        )
        .await
        .unwrap();
        assert_eq!(names(&page), ["Initech 100%", "Globex", "acme"]);

        for (descending, expected) in [
            (true, ["Globex", "acme", "Initech 100%"]),
            (false, ["acme", "Initech 100%", "Globex"]),
        ] {
            let by_sites = ListQuery {
                sort: Sort::Sites,
                descending,
                ..query()
            };
            assert_eq!(names(&list(conn, &by_sites).await.unwrap()), expected);
        }

        let updated = |c: &CompanyRow| c.company.updated_at;
        let before = row(&pool, globex.id).await.unwrap();
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.push(1);
        set_logo(&pool, globex.id, &Avatar::new(png).unwrap())
            .await
            .unwrap();
        let with_logo = row(&pool, globex.id).await.unwrap();
        assert!(updated(&with_logo) > updated(&before));
        for (sort, descending, expected) in [
            (Sort::Created, false, ["Globex", "acme", "Initech 100%"]),
            (Sort::Created, true, ["Initech 100%", "acme", "Globex"]),
            (Sort::Updated, false, ["acme", "Initech 100%", "Globex"]),
            (Sort::Updated, true, ["Globex", "Initech 100%", "acme"]),
        ] {
            let by = ListQuery {
                sort,
                descending,
                ..query()
            };
            assert_eq!(names(&list(conn, &by).await.unwrap()), expected);
        }
        assert!(remove_logo(&pool, globex.id).await.unwrap());
        let without = row(&pool, globex.id).await.unwrap();
        assert!(updated(&without) > updated(&with_logo));
        // There was none to remove.
        assert!(!remove_logo(&pool, globex.id).await.unwrap());
        assert_eq!(
            updated(&row(&pool, globex.id).await.unwrap()),
            updated(&without)
        );

        let page = list(
            conn,
            &ListQuery {
                search: "glob",
                ..query()
            },
        )
        .await
        .unwrap();
        assert_eq!(names(&page), ["Globex"]);
        assert_eq!((page.matching, page.total), (1, 3));
        let page = list(
            conn,
            &ListQuery {
                search: "0%",
                ..query()
            },
        )
        .await
        .unwrap();
        assert_eq!(names(&page), ["Initech 100%"]);
        let page = list(
            conn,
            &ListQuery {
                search: "a%",
                ..query()
            },
        )
        .await
        .unwrap();
        assert!(page.rows.is_empty());

        let only = [acme.id];
        let page = list(
            conn,
            &ListQuery {
                only: Some(&only),
                ..query()
            },
        )
        .await
        .unwrap();
        assert_eq!((names(&page), page.total), (vec!["acme"], 1));

        let page = list(
            conn,
            &ListQuery {
                offset: 1,
                limit: 1,
                ..query()
            },
        )
        .await
        .unwrap();
        assert_eq!(names(&page), ["Globex"]);
        let page = list(
            conn,
            &ListQuery {
                include_archived: true,
                ..query()
            },
        )
        .await
        .unwrap();
        assert_eq!(page.total, 4);
    }

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn logos_and_primary_sites(pool: PgPool) {
        let conn = &mut pool.acquire().await.unwrap();
        let acme = company(conn, "Acme").await;

        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.push(1);
        let at = set_logo(&pool, acme.id, &Avatar::new(png.clone()).unwrap())
            .await
            .unwrap();
        assert_eq!(get(&pool, acme.id).await.unwrap().logo_updated_at, Some(at));
        assert_eq!(logo(&pool, acme.id).await.unwrap().unwrap().data, png);
        assert!(remove_logo(&pool, acme.id).await.unwrap());
        assert!(logo(&pool, acme.id).await.unwrap().is_none());

        assert!(primary_site(&pool, acme.id).await.unwrap().is_none());
        let address = Address::new(AddressInput {
            name: "Head office",
            address_1: "1 Main St",
            ..AddressInput::default()
        })
        .unwrap();
        let first = set_primary_site(conn, acme.id, &address).await.unwrap();
        let moved = Address {
            city: "Springfield".into(),
            ..address
        };
        let second = set_primary_site(conn, acme.id, &moved).await.unwrap();
        assert_eq!(first.id, second.id);
        assert_eq!(
            primary_site(&pool, acme.id)
                .await
                .unwrap()
                .unwrap()
                .address
                .city,
            "Springfield"
        );
    }
}
