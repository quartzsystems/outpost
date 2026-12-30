// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Enrollment tokens, and enrolling a device with one.

use model::{
    CompanyId, DeviceFacts, DeviceId, EnrollmentToken, EnrollmentTokenId, NewEnrollmentToken,
    SiteId, UserId,
};
use sqlx::{PgConnection, PgExecutor};
use uuid::Uuid;

use crate::Error;

macro_rules! to_token {
    ($r:expr) => {
        EnrollmentToken {
            id: EnrollmentTokenId::from_uuid($r.id),
            company_id: CompanyId::from_uuid($r.company_id),
            company_name: $r.company_name,
            site_id: SiteId::from_uuid($r.site_id),
            site_name: $r.site_name,
            name: $r.name,
            expires_at: $r.expires_at,
            max_uses: $r.max_uses,
            uses: $r.uses,
            created_at: $r.created_at,
            revoked_at: $r.revoked_at,
        }
    };
}

/// Stores a token for `site`. A site that is not the company's, or is
/// archived, is `Invalid`.
pub async fn create(
    conn: &mut PgConnection,
    company: CompanyId,
    site: SiteId,
    new: &NewEnrollmentToken,
    token_hash: &[u8; 32],
    created_by: UserId,
) -> Result<EnrollmentToken, Error> {
    sqlx::query!(
        "select s.id from company_sites s join companies c on c.id = s.company_id
         where s.id = $1 and s.company_id = $2 and s.archived_at is null and c.archived_at is null
         for share of s",
        site.as_uuid(),
        company.as_uuid(),
    )
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(Error::Invalid("unknown site"))?;
    let id = EnrollmentTokenId::new();
    sqlx::query!(
        r#"insert into rmm_enrollment_tokens
             (id, company_id, site_id, name, token_hash, expires_at, max_uses, created_by)
           values ($1, $2, $3, $4, $5, now() + make_interval(days => $6), $7, $8)"#,
        id.as_uuid(),
        company.as_uuid(),
        site.as_uuid(),
        new.name,
        token_hash.as_slice(),
        i32::from(new.expires_in_days),
        new.max_uses,
        created_by.as_uuid(),
    )
    .execute(&mut *conn)
    .await?;
    get(conn, id).await
}

pub async fn get<'e>(
    ex: impl PgExecutor<'e>,
    id: EnrollmentTokenId,
) -> Result<EnrollmentToken, Error> {
    let r = sqlx::query!(
        r#"select t.id, t.company_id, c.name as company_name, t.site_id, s.name as site_name,
                  t.name, t.expires_at, t.max_uses, t.uses, t.created_at, t.revoked_at
           from rmm_enrollment_tokens t
           join companies c on c.id = t.company_id
           join company_sites s on s.id = t.site_id
           where t.id = $1"#,
        id.as_uuid(),
    )
    .fetch_optional(ex)
    .await?
    .ok_or(Error::NotFound)?;
    Ok(to_token!(r))
}

/// The tokens that are not revoked, newest first; those that expired over a
/// month ago are left out.
pub async fn list<'e>(
    ex: impl PgExecutor<'e>,
    only: Option<&[CompanyId]>,
) -> Result<Vec<EnrollmentToken>, Error> {
    let only: Option<Vec<Uuid>> = only.map(|o| o.iter().map(|id| id.as_uuid()).collect());
    let rows = sqlx::query!(
        r#"select t.id, t.company_id, c.name as company_name, t.site_id, s.name as site_name,
                  t.name, t.expires_at, t.max_uses, t.uses, t.created_at, t.revoked_at
           from rmm_enrollment_tokens t
           join companies c on c.id = t.company_id
           join company_sites s on s.id = t.site_id
           where t.revoked_at is null and t.expires_at > now() - interval '30 days'
             and ($1::uuid[] is null or t.company_id = any($1))
           order by t.created_at desc, t.id desc
           limit 500"#,
        only.as_deref(),
    )
    .fetch_all(ex)
    .await?;
    Ok(rows.into_iter().map(|r| to_token!(r)).collect())
}

/// Revokes a token; with `if_unused`, only one no device has used. Returns
/// whether it did: not for one already revoked, or used.
pub async fn revoke<'e>(
    ex: impl PgExecutor<'e>,
    id: EnrollmentTokenId,
    if_unused: bool,
) -> Result<bool, Error> {
    let done = sqlx::query!(
        "update rmm_enrollment_tokens set revoked_at = now()
         where id = $1 and revoked_at is null and (not $2 or uses = 0)",
        id.as_uuid(),
        if_unused,
    )
    .execute(ex)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Why a device was not enrolled.
#[derive(Debug, thiserror::Error)]
pub enum Refusal {
    #[error("the enrollment token is not valid")]
    UnknownToken,
    #[error("the enrollment token has expired")]
    Expired,
    #[error("the enrollment token was revoked")]
    Revoked,
    #[error("the enrollment token has been used as often as it may be")]
    UsedUp,
    #[error("the device's key was revoked")]
    KeyRevoked,
    #[error("the device's key belongs to another device")]
    KeyInUse,
    #[error(transparent)]
    Db(#[from] Error),
}

impl From<sqlx::Error> for Refusal {
    fn from(e: sqlx::Error) -> Self {
        Self::Db(e.into())
    }
}

/// A token that may be used now.
#[derive(Debug, Clone, Copy)]
pub struct Usable {
    pub id: EnrollmentTokenId,
    pub company_id: CompanyId,
    pub site_id: SiteId,
}

/// The token with this hash if it may be used now, or why not. A token of an
/// archived company or site counts as revoked. Locks it when `lock` is set.
pub async fn usable(
    conn: &mut PgConnection,
    token_hash: &[u8; 32],
    lock: bool,
) -> Result<Usable, Refusal> {
    if lock {
        sqlx::query!(
            "select id from rmm_enrollment_tokens where token_hash = $1 for update",
            token_hash.as_slice()
        )
        .fetch_optional(&mut *conn)
        .await?;
    }
    let r = sqlx::query!(
        r#"select t.id, t.company_id, t.site_id,
                  (t.revoked_at is not null or c.archived_at is not null
                   or s.archived_at is not null) as "revoked!",
                  t.expires_at <= now() as "expired!",
                  coalesce(t.uses >= t.max_uses, false) as "used_up!"
           from rmm_enrollment_tokens t
           join companies c on c.id = t.company_id
           join company_sites s on s.id = t.site_id
           where t.token_hash = $1"#,
        token_hash.as_slice(),
    )
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(Refusal::UnknownToken)?;
    if r.revoked {
        Err(Refusal::Revoked)
    } else if r.expired {
        Err(Refusal::Expired)
    } else if r.used_up {
        Err(Refusal::UsedUp)
    } else {
        Ok(Usable {
            id: EnrollmentTokenId::from_uuid(r.id),
            company_id: CompanyId::from_uuid(r.company_id),
            site_id: SiteId::from_uuid(r.site_id),
        })
    }
}

/// A device that asks to be enrolled.
#[derive(Debug)]
pub struct NewDevice<'a> {
    pub public_key: &'a [u8; 32],
    pub machine_id_hash: &'a [u8; 32],
    pub facts: &'a DeviceFacts,
    /// The host name it reaches this instance by.
    pub server_host: &'a str,
}

/// The device a token was used for.
#[derive(Debug, Clone, Copy)]
pub struct Enrolled {
    pub device_id: DeviceId,
    pub token: Usable,
    /// False for one that was known and got a new key.
    pub is_new: bool,
}

/// Uses the token once: adds the device to the token's site, or, when the
/// company already has one with this machine id, gives that one the new key.
/// It keeps its row, site and friendly name.
pub async fn enroll(
    conn: &mut PgConnection,
    token_hash: &[u8; 32],
    new: &NewDevice<'_>,
) -> Result<Enrolled, Refusal> {
    let token = usable(conn, token_hash, true).await?;
    let existing = sqlx::query_scalar!(
        "select id from rmm_devices
         where company_id = $1 and machine_id_hash = $2 and archived_at is null for update",
        token.company_id.as_uuid(),
        new.machine_id_hash.as_slice(),
    )
    .fetch_optional(&mut *conn)
    .await?;
    // A key names one device for good: an archived one's is never accepted
    // again.
    let owner = sqlx::query!(
        r#"select id, archived_at is not null as "archived!"
           from rmm_devices where public_key = $1"#,
        new.public_key.as_slice(),
    )
    .fetch_optional(&mut *conn)
    .await?;
    match owner {
        Some(o) if o.archived => return Err(Refusal::KeyRevoked),
        Some(o) if Some(o.id) != existing => return Err(Refusal::KeyInUse),
        _ => {}
    }

    let device_id = match existing {
        Some(id) => {
            sqlx::query!(
                "update rmm_devices
                 set public_key = $2, server_host = $3, enrollment_token_id = $4
                 where id = $1",
                id,
                new.public_key.as_slice(),
                new.server_host,
                token.id.as_uuid(),
            )
            .execute(&mut *conn)
            .await?;
            let id = DeviceId::from_uuid(id);
            crate::devices::set_facts(&mut *conn, id, new.facts).await?;
            id
        }
        None => {
            let id = DeviceId::new();
            let f = new.facts;
            sqlx::query!(
                r#"insert into rmm_devices
                     (id, company_id, site_id, name, friendly_name, machine_id_hash, public_key,
                      server_host, os_family, os_name, os_version, arch, device_type, is_virtual,
                      last_user, last_restart_at, enrollment_token_id)
                   values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15,
                           $16, $17)"#,
                id.as_uuid(),
                token.company_id.as_uuid(),
                token.site_id.as_uuid(),
                f.host_name,
                f.first_friendly_name(),
                new.machine_id_hash.as_slice(),
                new.public_key.as_slice(),
                new.server_host,
                f.os_family.as_str(),
                f.os_name,
                f.os_version,
                f.arch,
                f.device_type.as_str(),
                f.is_virtual,
                f.last_user,
                f.last_restart,
                token.id.as_uuid(),
            )
            .execute(&mut *conn)
            .await?;
            id
        }
    };
    sqlx::query!(
        "update rmm_enrollment_tokens set uses = uses + 1 where id = $1",
        token.id.as_uuid()
    )
    .execute(&mut *conn)
    .await?;
    Ok(Enrolled {
        device_id,
        token,
        is_new: existing.is_none(),
    })
}

#[cfg(test)]
pub(crate) mod tests {
    #![allow(clippy::unwrap_used)]

    use model::{Address, AddressInput, DeviceType, NewCompany, NewUser, OsFamily, Role};
    use sqlx::PgPool;

    use super::*;

    pub fn facts(name: &str) -> DeviceFacts {
        DeviceFacts {
            host_name: name.to_owned(),
            os_family: OsFamily::Linux,
            os_name: "Debian GNU/Linux".to_owned(),
            os_version: "12".to_owned(),
            arch: "x86_64".to_owned(),
            device_type: DeviceType::Server,
            is_virtual: true,
            last_user: None,
            last_restart: None,
        }
    }

    pub async fn second_site(conn: &mut PgConnection, company: CompanyId, name: &str) -> SiteId {
        let address = Address::new(AddressInput {
            name,
            address_1: "1 Main St",
            ..AddressInput::default()
        })
        .unwrap();
        crate::sites::create(conn, company, &address)
            .await
            .unwrap()
            .id
    }

    /// A new company with one site.
    pub async fn site(conn: &mut PgConnection, company: &str, name: &str) -> (CompanyId, SiteId) {
        let company = crate::companies::create(conn, &NewCompany::new(company, None).unwrap())
            .await
            .unwrap()
            .id;
        let site = second_site(conn, company, name).await;
        (company, site)
    }

    async fn user(conn: &mut PgConnection) -> UserId {
        let email = format!("{}@example.com", Uuid::now_v7());
        let new = NewUser::new(&email, "A", "", Role::Admin).unwrap();
        crate::users::create(conn, &new, "hash").await.unwrap().id
    }

    async fn token(
        conn: &mut PgConnection,
        company: CompanyId,
        site: SiteId,
        hash: u8,
        max_uses: Option<i32>,
    ) -> EnrollmentToken {
        let by = user(conn).await;
        let new = NewEnrollmentToken::new(None, None, max_uses).unwrap();
        create(conn, company, site, &new, &[hash; 32], by)
            .await
            .unwrap()
    }

    /// Enrolls a device whose key and machine id are all `n`.
    pub async fn enroll(
        conn: &mut PgConnection,
        company: CompanyId,
        site: SiteId,
        n: u8,
        facts: &DeviceFacts,
    ) -> DeviceId {
        token(conn, company, site, n, None).await;
        super::enroll(conn, &[n; 32], &device(n, n, facts))
            .await
            .unwrap()
            .device_id
    }

    fn device(key: u8, machine: u8, facts: &DeviceFacts) -> NewDevice<'_> {
        NewDevice {
            public_key: KEYS[key as usize],
            machine_id_hash: KEYS[machine as usize],
            facts,
            server_host: "outpost.example.com",
        }
    }

    const KEYS: [&[u8; 32]; 6] = [&[0; 32], &[1; 32], &[2; 32], &[3; 32], &[4; 32], &[5; 32]];

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn a_token_is_refused_for_the_right_reason(pool: PgPool) {
        let conn: &mut PgConnection = &mut pool.acquire().await.unwrap();
        let (acme, hq) = site(conn, "Acme", "HQ").await;
        let (globex, main) = site(conn, "Globex", "Main").await;
        let f = facts("a");
        let try_with = async |conn: &mut PgConnection, hash: u8, n: u8| {
            super::enroll(conn, &[hash; 32], &device(n, n, &f)).await
        };

        assert!(matches!(
            try_with(conn, 9, 1).await,
            Err(Refusal::UnknownToken)
        ));
        let once = token(conn, acme, hq, 1, Some(1)).await;
        let first = try_with(conn, 1, 1).await.unwrap();
        assert!(first.is_new);
        assert_eq!(first.token.company_id, acme);
        assert!(matches!(try_with(conn, 1, 2).await, Err(Refusal::UsedUp)));
        assert_eq!(get(&mut *conn, once.id).await.unwrap().uses, 1);

        let t = token(conn, acme, hq, 2, None).await;
        sqlx::query("update rmm_enrollment_tokens set expires_at = now() where id = $1")
            .bind(t.id.as_uuid())
            .execute(&mut *conn)
            .await
            .unwrap();
        assert!(matches!(try_with(conn, 2, 2).await, Err(Refusal::Expired)));

        let t = token(conn, acme, hq, 3, None).await;
        assert!(revoke(&mut *conn, t.id, true).await.unwrap());
        assert!(!revoke(&mut *conn, t.id, false).await.unwrap());
        assert!(matches!(try_with(conn, 3, 2).await, Err(Refusal::Revoked)));
        // One in use is not "unused".
        assert!(!revoke(&mut *conn, once.id, true).await.unwrap());

        token(conn, globex, main, 4, None).await;
        crate::companies::archive(conn, globex).await.unwrap();
        assert!(matches!(try_with(conn, 4, 2).await, Err(Refusal::Revoked)));

        // Neither another company's site nor an archived company takes one.
        let by = user(conn).await;
        let new = NewEnrollmentToken::new(None, None, None).unwrap();
        for (company, site) in [(acme, main), (globex, main)] {
            assert!(matches!(
                create(conn, company, site, &new, &[7; 32], by).await,
                Err(Error::Invalid(_))
            ));
        }
        let listed = list(&mut *conn, Some(&[acme])).await.unwrap();
        assert_eq!(listed.len(), 2, "all but the revoked one");
    }

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn the_same_machine_keeps_its_row_and_an_archived_key_stays_refused(pool: PgPool) {
        let conn: &mut PgConnection = &mut pool.acquire().await.unwrap();
        let (acme, hq) = site(conn, "Acme", "HQ").await;
        let (globex, main) = site(conn, "Globex", "Main").await;
        token(conn, acme, hq, 1, None).await;
        token(conn, globex, main, 2, None).await;
        let f = facts("a");
        let first = super::enroll(conn, &[1; 32], &device(1, 1, &f))
            .await
            .unwrap();
        crate::devices::set_friendly_name(&mut *conn, first.device_id, "Front desk")
            .await
            .unwrap();

        let again = super::enroll(conn, &[1; 32], &device(2, 1, &f))
            .await
            .unwrap();
        assert_eq!((again.device_id, again.is_new), (first.device_id, false));
        let d = crate::devices::get(&mut *conn, first.device_id)
            .await
            .unwrap();
        assert_eq!(d.friendly_name, "Front desk");
        let c = crate::devices::credentials(&mut *conn, first.device_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(c.public_key, [2; 32]);

        // The same machine in another company is another device; a key in use
        // elsewhere is refused.
        assert!(matches!(
            super::enroll(conn, &[2; 32], &device(2, 1, &f)).await,
            Err(Refusal::KeyInUse)
        ));
        let other = super::enroll(conn, &[2; 32], &device(3, 1, &f))
            .await
            .unwrap();
        assert_ne!(other.device_id, first.device_id);

        crate::devices::archive(&mut *conn, first.device_id, None)
            .await
            .unwrap();
        assert!(matches!(
            super::enroll(conn, &[1; 32], &device(2, 1, &f)).await,
            Err(Refusal::KeyRevoked)
        ));
        let fresh = super::enroll(conn, &[1; 32], &device(4, 1, &f))
            .await
            .unwrap();
        assert!(fresh.is_new);
    }
}
