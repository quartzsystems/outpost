// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! An organization's home page: its Quick Notes, its locations and
//! who changed what.

use model::{OffsetDateTime, OrganizationId, UserId};
use sqlx::PgExecutor;
use uuid::Uuid;

use crate::Error;

/// The longest Quick Notes, in characters.
pub const QUICK_NOTES_MAX: usize = 20_000;

/// The organization's Quick Notes, in Markdown; empty without any.
pub async fn quick_notes<'e>(
    ex: impl PgExecutor<'e>,
    organization: OrganizationId,
) -> Result<String, Error> {
    sqlx::query_scalar!(
        "select quick_notes from organizations where id = $1",
        organization.as_uuid()
    )
    .fetch_optional(ex)
    .await?
    .ok_or(Error::NotFound)
}

/// Replaces the organization's Quick Notes; whether they changed.
pub async fn set_quick_notes<'e>(
    ex: impl PgExecutor<'e>,
    organization: OrganizationId,
    notes: &str,
) -> Result<bool, Error> {
    if notes.chars().count() > QUICK_NOTES_MAX {
        return Err(Error::Invalid("at most 20,000 characters"));
    }
    let done = sqlx::query!(
        "update organizations set quick_notes = $2 where id = $1 and quick_notes <> $2",
        organization.as_uuid(),
        notes,
    )
    .execute(ex)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// The organization's locations, archived ones left out: the primary one
/// first, then by name.
pub async fn locations<'e>(
    ex: impl PgExecutor<'e>,
    organization: OrganizationId,
    limit: i64,
) -> Result<Vec<(Uuid, String)>, Error> {
    let rows = sqlx::query!(
        "select id, name from organization_locations
         where organization_id = $1 and archived_at is null
         order by is_primary desc, lower(name), id
         limit $2",
        organization.as_uuid(),
        limit,
    )
    .fetch_all(ex)
    .await?;
    Ok(rows.into_iter().map(|r| (r.id, r.name)).collect())
}

/// The audit actions the activity feed shows: changes to the organization.
pub const ACTIVITY_ACTIONS: &[&str] = &[
    "organization.create",
    "organization.update",
    "organization.quick_notes_update",
];

/// One change in the activity feed.
#[derive(Debug, Clone)]
pub struct Activity {
    pub id: Uuid,
    pub at: OffsetDateTime,
    pub action: String,
    pub actor_id: Option<UserId>,
    /// The actor's name, or their email without one.
    pub actor_name: Option<String>,
    pub actor_avatar_updated_at: Option<OffsetDateTime>,
}

/// The organization's latest changes, newest first.
pub async fn activity<'e>(
    ex: impl PgExecutor<'e>,
    organization: OrganizationId,
    limit: i64,
) -> Result<Vec<Activity>, Error> {
    let actions: Vec<String> = ACTIVITY_ACTIONS.iter().map(|a| (*a).to_owned()).collect();
    let rows = sqlx::query!(
        r#"select a.id, a.at, a.action, a.actor_id,
                  coalesce(nullif(btrim(coalesce(u.first_name, '') || ' ' || coalesce(u.last_name, '')), ''),
                           u.email) as actor_name,
                  av.updated_at as "avatar_updated_at?"
           from audit_log a
           left join users u on u.id = a.actor_id
           left join user_avatars av on av.user_id = a.actor_id
           where a.organization_id = $1 and a.action = any($2)
           order by a.at desc, a.id desc
           limit $3"#,
        organization.as_uuid(),
        &actions,
        limit,
    )
    .fetch_all(ex)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| Activity {
            id: r.id,
            at: r.at,
            action: r.action,
            actor_id: r.actor_id.map(UserId::from_uuid),
            actor_name: r.actor_name,
            actor_avatar_updated_at: r.avatar_updated_at,
        })
        .collect())
}
