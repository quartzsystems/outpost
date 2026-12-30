// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The views of the tables of devices that people made for themselves. Every
//! function takes whose: nobody gets at another's.

use model::{DeviceTable, DeviceViewId, OwnDeviceView, UserId};
use serde::{Serialize, de::DeserializeOwned};
use sqlx::PgConnection;

use crate::Error;

/// How many views a person can have.
pub const MAX_VIEWS: i64 = 50;

/// A word of a fixed list, as it is stored.
fn word(value: impl Serialize) -> Result<String, Error> {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(text)) => Ok(text),
        other => Err(Error::Corrupt(format!("{other:?} is no word"))),
    }
}

fn read<T: DeserializeOwned>(value: serde_json::Value) -> Result<T, Error> {
    serde_json::from_value(value).map_err(|e| Error::Corrupt(e.to_string()))
}

macro_rules! views {
    ($ex:expr, $rest:literal $(, $arg:expr)* $(,)?) => {
        sqlx::query!(
            r#"select id, name, description, opens_first, density, rows_per_page, sort, descending,
                      refresh_seconds, columns, conditions, starred_at is not null as "starred!"
               from rmm_device_views "# + $rest
            $(, $arg)*
        )
        .fetch_all($ex)
        .await?
        .into_iter()
        .map(|r| {
            Ok(OwnDeviceView {
                id: DeviceViewId::from_uuid(r.id),
                starred: r.starred,
                table: DeviceTable {
                    name: r.name,
                    description: r.description,
                    opens_first: r.opens_first,
                    density: read(r.density.into())?,
                    rows_per_page: r.rows_per_page,
                    sort: read(r.sort.into())?,
                    descending: r.descending,
                    refresh_seconds: r.refresh_seconds,
                    columns: read(r.columns.into())?,
                    conditions: read(r.conditions)?,
                },
            })
        })
        .collect::<Result<Vec<OwnDeviceView>, Error>>()
    };
}

/// A person's views: the starred ones in the order they were starred, then
/// the others by name.
pub async fn list(conn: &mut PgConnection, user: UserId) -> Result<Vec<OwnDeviceView>, Error> {
    views!(
        conn,
        "where user_id = $1 order by starred_at nulls last, lower(name), id",
        user.as_uuid(),
    )
}

pub async fn get(
    conn: &mut PgConnection,
    user: UserId,
    id: DeviceViewId,
) -> Result<OwnDeviceView, Error> {
    views!(
        conn,
        "where user_id = $1 and id = $2",
        user.as_uuid(),
        id.as_uuid(),
    )?
    .pop()
    .ok_or(Error::NotFound)
}

/// Has one person's changes wait for each other, and takes "opens first" from
/// the others where the new one has it.
async fn begin(conn: &mut PgConnection, user: UserId, first: bool) -> Result<(), Error> {
    sqlx::query!(
        "select id from users where id = $1 for no key update",
        user.as_uuid()
    )
    .fetch_optional(&mut *conn)
    .await?;
    if first {
        sqlx::query!(
            "update rmm_device_views set opens_first = false where user_id = $1 and opens_first",
            user.as_uuid()
        )
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Adds a checked view, not starred. Call it in a transaction.
pub async fn create(
    conn: &mut PgConnection,
    user: UserId,
    t: &DeviceTable,
) -> Result<OwnDeviceView, Error> {
    begin(conn, user, t.opens_first).await?;
    let have = sqlx::query_scalar!(
        r#"select count(*) as "n!" from rmm_device_views where user_id = $1"#,
        user.as_uuid()
    )
    .fetch_one(&mut *conn)
    .await?;
    if have >= MAX_VIEWS {
        return Err(Error::Invalid("you have as many views as there can be: 50"));
    }
    let id = DeviceViewId::new();
    let columns = t.columns.iter().map(|c| c.as_str().to_owned());
    sqlx::query!(
        "insert into rmm_device_views
           (id, user_id, name, description, opens_first, density, rows_per_page, sort, descending,
            refresh_seconds, columns, conditions)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
        id.as_uuid(),
        user.as_uuid(),
        t.name,
        t.description,
        t.opens_first,
        word(t.density)?,
        t.rows_per_page,
        t.sort.as_str(),
        t.descending,
        t.refresh_seconds,
        &columns.collect::<Vec<_>>(),
        serde_json::to_value(&t.conditions).map_err(|e| Error::Corrupt(e.to_string()))?,
    )
    .execute(&mut *conn)
    .await?;
    get(conn, user, id).await
}

/// Replaces a view with a checked one. Call it in a transaction.
pub async fn update(
    conn: &mut PgConnection,
    user: UserId,
    id: DeviceViewId,
    t: &DeviceTable,
) -> Result<OwnDeviceView, Error> {
    begin(conn, user, t.opens_first).await?;
    let columns = t.columns.iter().map(|c| c.as_str().to_owned());
    sqlx::query!(
        "update rmm_device_views set
             name = $3, description = $4, opens_first = $5, density = $6, rows_per_page = $7,
             sort = $8, descending = $9, refresh_seconds = $10, columns = $11, conditions = $12,
             updated_at = now()
         where id = $1 and user_id = $2",
        id.as_uuid(),
        user.as_uuid(),
        t.name,
        t.description,
        t.opens_first,
        word(t.density)?,
        t.rows_per_page,
        t.sort.as_str(),
        t.descending,
        t.refresh_seconds,
        &columns.collect::<Vec<_>>(),
        serde_json::to_value(&t.conditions).map_err(|e| Error::Corrupt(e.to_string()))?,
    )
    .execute(&mut *conn)
    .await?;
    get(conn, user, id).await
}

/// Puts a view after the other tabs, or takes it from them.
pub async fn star(
    conn: &mut PgConnection,
    user: UserId,
    id: DeviceViewId,
    starred: bool,
) -> Result<OwnDeviceView, Error> {
    sqlx::query!(
        "update rmm_device_views
         set starred_at = case when $3 then coalesce(starred_at, clock_timestamp()) end
         where id = $1 and user_id = $2",
        id.as_uuid(),
        user.as_uuid(),
        starred,
    )
    .execute(&mut *conn)
    .await?;
    get(conn, user, id).await
}

pub async fn delete(conn: &mut PgConnection, user: UserId, id: DeviceViewId) -> Result<(), Error> {
    let done = sqlx::query!(
        "delete from rmm_device_views where id = $1 and user_id = $2",
        id.as_uuid(),
        user.as_uuid(),
    )
    .execute(conn)
    .await?;
    if done.rows_affected() == 0 {
        return Err(Error::NotFound);
    }
    Ok(())
}
