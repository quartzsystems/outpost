// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! PostgreSQL pool, repositories and the migration runner.
//!
//! SQL is written by hand in `sqlx::query!` macros, checked at compile time
//! against the `.sqlx/` offline cache. Repository functions take a connection
//! (`&mut PgConnection`) so callers can group a change and its audit row in one
//! transaction.

pub mod alerts;
pub mod audit;
pub mod avatars;
pub mod command_keys;
pub mod communicators;
pub mod companies;
pub mod device_groups;
pub mod device_list;
pub mod device_views;
pub mod devices;
pub mod enrollment;
mod error;
pub mod exclusions;
pub mod groups;
pub mod guests;
pub mod instance_keys;
pub mod inventory;
pub mod jobs;
pub mod maintenance;
pub mod metrics;
pub mod mfa;
pub mod migrate;
pub mod packages;
pub mod password_resets;
pub mod policies;
pub mod remote_credentials;
pub mod remote_desktops;
pub mod remote_sessions;
pub mod roles;
pub mod rotation;
pub mod scheduled_tasks;
pub mod sessions;
pub mod settings;
pub mod sites;
pub mod tasks;
pub mod terminals;
pub mod uninstalls;
pub mod updates;
pub mod users;

use std::time::Duration;

pub use error::Error;
pub use migrate::{MIGRATOR, SchemaStatus};
pub use sqlx::{
    PgConnection, PgExecutor, PgPool, Postgres, Transaction, postgres::PgConnectOptions,
};

/// Opens a connection pool. Does not migrate.
pub async fn connect(database_url: &str) -> Result<PgPool, Error> {
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(16)
        .acquire_timeout(Duration::from_secs(5))
        .after_connect(|conn, _| {
            // Compiling a query takes PostgreSQL half a second, and none of
            // ours runs for long enough to be worth that.
            Box::pin(async move {
                sqlx::query("set jit = off").execute(conn).await?;
                Ok(())
            })
        })
        .connect(database_url)
        .await?;
    Ok(pool)
}

/// Round-trips a trivial query, for readiness checks.
pub async fn ping(pool: &PgPool) -> Result<(), Error> {
    sqlx::query!("select 1 as one").fetch_one(pool).await?;
    Ok(())
}
