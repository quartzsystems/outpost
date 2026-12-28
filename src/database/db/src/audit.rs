// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The append-only audit log. Write entries in the same transaction as the
//! change they record.

use std::net::IpAddr;

use model::{AuditId, CompanyId, OffsetDateTime, UserId};
use sqlx::PgExecutor;
use uuid::Uuid;

use crate::Error;

/// One audit event to record.
#[derive(Debug, Clone)]
pub struct Entry<'a> {
    pub actor_id: Option<UserId>,
    pub company_id: Option<CompanyId>,
    /// Dotted verb, for example `company.create` or `auth.login`.
    pub action: &'a str,
    /// Kind of resource acted on, for example `company`.
    pub resource_type: &'a str,
    pub resource_id: Option<Uuid>,
    pub ip: Option<IpAddr>,
    pub detail: serde_json::Value,
}

/// A recorded audit event.
#[derive(Debug, Clone)]
pub struct Record {
    pub id: AuditId,
    pub at: OffsetDateTime,
    pub actor_id: Option<UserId>,
    pub company_id: Option<CompanyId>,
    pub action: String,
    pub resource_type: String,
    pub resource_id: Option<Uuid>,
    pub ip: Option<String>,
    pub detail: serde_json::Value,
}

pub async fn record<'e>(ex: impl PgExecutor<'e>, e: &Entry<'_>) -> Result<AuditId, Error> {
    let id = AuditId::new();
    sqlx::query!(
        r#"insert into audit_log (id, actor_id, company_id, action, resource_type, resource_id, ip, detail)
           values ($1, $2, $3, $4, $5, $6, $7::text::inet, $8)"#,
        id.as_uuid(),
        e.actor_id.map(|u| u.as_uuid()),
        e.company_id.map(|o| o.as_uuid()),
        e.action,
        e.resource_type,
        e.resource_id,
        e.ip.map(|ip| ip.to_string()),
        e.detail,
    )
    .execute(ex)
    .await?;
    Ok(id)
}

/// Audit records about one resource, oldest first.
pub async fn for_resource<'e>(
    ex: impl PgExecutor<'e>,
    resource_type: &str,
    resource_id: Uuid,
) -> Result<Vec<Record>, Error> {
    let rows = sqlx::query!(
        r#"select id, at, actor_id, company_id, action, resource_type, resource_id,
                  host(ip) as ip, detail
           from audit_log where resource_type = $1 and resource_id = $2
           order by at, id"#,
        resource_type,
        resource_id,
    )
    .fetch_all(ex)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| Record {
            id: AuditId::from_uuid(r.id),
            at: r.at,
            actor_id: r.actor_id.map(UserId::from_uuid),
            company_id: r.company_id.map(CompanyId::from_uuid),
            action: r.action,
            resource_type: r.resource_type,
            resource_id: r.resource_id,
            ip: r.ip,
            detail: r.detail,
        })
        .collect())
}

/// What part of the log to read; every filter is optional.
#[derive(Debug, Clone, Default)]
pub struct LogQuery {
    /// Only what this user did.
    pub actor: Option<UserId>,
    /// Only what happened in this company.
    pub company: Option<CompanyId>,
    /// Only actions on this kind of resource: the part of the action before
    /// the dot, such as `company` or `auth`.
    pub category: Option<String>,
    /// Only entries outside any company or in one of these; `None` for
    /// every company.
    pub within: Option<Vec<CompanyId>>,
    pub limit: i64,
    pub offset: i64,
}

/// A log entry, with the names of who did it and of what it was done to.
#[derive(Debug, Clone)]
pub struct LogEntry {
    pub id: AuditId,
    pub at: OffsetDateTime,
    pub action: String,
    pub actor_id: Option<UserId>,
    /// The actor's name, or their email without one.
    pub actor_name: Option<String>,
    pub actor_avatar_updated_at: Option<OffsetDateTime>,
    pub company: Option<(CompanyId, i64, String)>,
    pub resource_type: String,
    pub resource_id: Option<Uuid>,
    /// What the resource is called now, for the kinds that have a name.
    pub resource_name: Option<String>,
    /// Its nine-digit id, for the kinds with a page of their own.
    pub resource_short_id: Option<i64>,
    pub ip: Option<String>,
    pub detail: serde_json::Value,
}

/// One page of the log, newest first, and how many entries match in all.
pub async fn search<'e>(
    ex: impl PgExecutor<'e>,
    q: &LogQuery,
) -> Result<(Vec<LogEntry>, i64), Error> {
    let within: Option<Vec<Uuid>> = q
        .within
        .as_ref()
        .map(|companies| companies.iter().map(|o| o.as_uuid()).collect());
    let rows = sqlx::query!(
        r#"select a.id, a.at, a.action, a.actor_id, a.resource_type, a.resource_id,
                  host(a.ip) as ip, a.detail,
                  coalesce(nullif(btrim(coalesce(u.first_name, '') || ' ' || coalesce(u.last_name, '')), ''),
                           u.email) as actor_name,
                  av.updated_at as "avatar_updated_at?",
                  o.id as "company_id?", o.short_id as "company_short_id?", o.name as "company_name?",
                  case a.resource_type
                      when 'company' then ro.name
                      when 'user' then coalesce(nullif(btrim(coalesce(tu.first_name, '') || ' '
                                                             || coalesce(tu.last_name, '')), ''),
                                                tu.email)
                      when 'group' then g.name
                      when 'role' then r.name
                      when 'site' then st.name
                      when 'device' then d.friendly_name
                      when 'enrollment_token' then et.name
                  end as resource_name,
                  case a.resource_type
                      when 'company' then ro.short_id
                      when 'user' then tu.short_id
                      when 'device' then d.short_id
                  end as resource_short_id,
                  count(*) over () as "total!"
           from audit_log a
           left join users u on u.id = a.actor_id
           left join user_avatars av on av.user_id = a.actor_id
           left join companies o on o.id = a.company_id
           left join companies ro on a.resource_type = 'company' and ro.id = a.resource_id
           left join users tu on a.resource_type = 'user' and tu.id = a.resource_id
           left join groups g on a.resource_type = 'group' and g.id = a.resource_id
           left join roles r on a.resource_type = 'role' and r.id = a.resource_id
           left join company_sites st on a.resource_type = 'site' and st.id = a.resource_id
           left join rmm_devices d on a.resource_type = 'device' and d.id = a.resource_id
           left join rmm_enrollment_tokens et
                  on a.resource_type = 'enrollment_token' and et.id = a.resource_id
           where ($1::uuid is null or a.actor_id = $1)
             and ($2::uuid is null or a.company_id = $2)
             and ($3::text is null or split_part(a.action, '.', 1) = $3)
             and ($4::uuid[] is null or a.company_id is null or a.company_id = any($4))
           order by a.at desc, a.id desc
           limit $5 offset $6"#,
        q.actor.map(|u| u.as_uuid()),
        q.company.map(|o| o.as_uuid()),
        q.category.as_deref(),
        within.as_deref(),
        q.limit,
        q.offset,
    )
    .fetch_all(ex)
    .await?;
    let total = rows.first().map_or(0, |r| r.total);
    let entries = rows
        .into_iter()
        .map(|r| LogEntry {
            id: AuditId::from_uuid(r.id),
            at: r.at,
            action: r.action,
            actor_id: r.actor_id.map(UserId::from_uuid),
            actor_name: r.actor_name,
            actor_avatar_updated_at: r.avatar_updated_at,
            company: match (r.company_id, r.company_short_id, r.company_name) {
                (Some(id), Some(short), Some(name)) => {
                    Some((CompanyId::from_uuid(id), short, name))
                }
                _ => None,
            },
            resource_type: r.resource_type,
            resource_id: r.resource_id,
            resource_name: r.resource_name,
            resource_short_id: r.resource_short_id,
            ip: r.ip,
            detail: r.detail,
        })
        .collect();
    Ok((entries, total))
}

/// The kinds of action in the log, by the part before the dot, for a filter.
pub async fn categories<'e>(ex: impl PgExecutor<'e>) -> Result<Vec<String>, Error> {
    Ok(sqlx::query_scalar!(
        r#"select distinct split_part(action, '.', 1) as "category!" from audit_log order by 1"#
    )
    .fetch_all(ex)
    .await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::PgPool;

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn records_and_reads_back(pool: PgPool) {
        let rid = Uuid::now_v7();
        record(
            &pool,
            &Entry {
                actor_id: None,
                company_id: None,
                action: "auth.login_failed",
                resource_type: "user",
                resource_id: Some(rid),
                ip: Some("2001:db8::1".parse().unwrap()),
                detail: serde_json::json!({"reason": "test"}),
            },
        )
        .await
        .unwrap();
        let rows = for_resource(&pool, "user", rid).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].action, "auth.login_failed");
        assert_eq!(rows[0].ip.as_deref(), Some("2001:db8::1"));
        assert_eq!(rows[0].detail["reason"], "test");
    }
}
