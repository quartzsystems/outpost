// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! `outpost keys ...`: replacing the master key or an instance key. Each command refuses to run while
//! outpost.service is active (exit 5, as `outpost db`), runs in one
//! transaction that it checks by reopening what it wrote before committing,
//! and writes an audit row with `"via": "cli"` and counts, never key material.

use std::{
    io::Write,
    path::{Path, PathBuf},
    process::ExitCode,
};

use anyhow::{Context, Result};
use base64::{Engine, engine::general_purpose::STANDARD};
use clap::{Subcommand, ValueEnum};

use crate::{
    config::Config,
    db_cmd::{EXIT_FAILED, EXIT_SERVICE_RUNNING, service_running},
    keys::load_master_key,
};

#[derive(Debug, Subcommand)]
pub enum KeysCommand {
    /// Create a new master key file and rewrap every instance key with it.
    /// Then point master_key_file at the new file and back it up; the old file
    /// is left in place
    #[command(name = "rotate-master")]
    Master {
        /// Where to write the new key (created with mode 0600; an existing
        /// file is never overwritten)
        #[arg(long, value_name = "PATH")]
        new_key_file: PathBuf,
    },
    /// Replace an instance key: auth reseals every user's authenticator
    /// secret and the stored SMTP password; commands replaces the key that
    /// signs what devices are told to do, which they learn of when they connect
    #[command(name = "rotate-instance")]
    Instance {
        #[arg(long, value_enum)]
        purpose: Purpose,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Purpose {
    Auth,
    Commands,
}

impl Purpose {
    fn as_str(self) -> &'static str {
        match self {
            Self::Auth => db::instance_keys::AUTH,
            Self::Commands => db::instance_keys::COMMANDS,
        }
    }
}

pub async fn run(config: &Config, command: KeysCommand) -> ExitCode {
    if service_running() {
        eprintln!(
            "outpost keys: outpost.service is running; stop it first (systemctl stop outpost)"
        );
        return ExitCode::from(EXIT_SERVICE_RUNNING);
    }
    match execute(config, command).await {
        Ok(message) => {
            println!("{message}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("outpost keys: {e:#}");
            ExitCode::from(EXIT_FAILED)
        }
    }
}

async fn execute(config: &Config, command: KeysCommand) -> Result<String> {
    let pool = db::connect(config.database_url()?).await?;
    let master = load_master_key(&config.master_key_file)?;
    match command {
        KeysCommand::Master { new_key_file } => {
            let n = rotate_master(&pool, &master, &new_key_file).await?;
            Ok(format!(
                "rewrapped {n} instance keys with the new master key in {new}.\n\
                 Two steps are left:\n  \
                 1. set master_key_file = \"{new}\" in the configuration (or \
                 OUTPOST_MASTER_KEY_FILE), then start outpost;\n  \
                 2. back up {new}: without it the database cannot be read.\n\
                 The old key file {old} no longer opens anything; delete it once the new one is backed up.",
                new = new_key_file.display(),
                old = config.master_key_file.display(),
            ))
        }
        KeysCommand::Instance { purpose } => {
            let n = rotate_instance(&pool, &master, purpose).await?;
            Ok(match purpose {
                Purpose::Auth => format!(
                    "new auth key: resealed {n} secrets (authenticators and the SMTP password)"
                ),
                Purpose::Commands => format!(
                    "new command key: resealed {n} secrets; devices trust it once they connect"
                ),
            })
        }
    }
}

fn entry(action: &str, detail: serde_json::Value) -> db::audit::Entry<'_> {
    db::audit::Entry {
        actor_id: None,
        company_id: None,
        action,
        resource_type: "key",
        resource_id: None,
        ip: None,
        detail,
    }
}

/// Writes the new key first: a failure after that leaves an unused file, never
/// a database wrapped with a key nobody has.
pub async fn rotate_master(
    pool: &db::PgPool,
    master: &vault::MasterKey,
    new_key_file: &Path,
) -> Result<u64> {
    let (new, encoded) = vault::MasterKey::generate()?;
    write_new_key(new_key_file, &encoded)?;
    let mut tx = pool.begin().await?;
    let n = db::rotation::rewrap_instance_keys(&mut tx, master, &new)
        .await
        .with_context(|| {
            format!(
                "nothing was changed; delete the unused {}",
                new_key_file.display()
            )
        })?;
    db::audit::record(
        &mut *tx,
        &entry(
            "keys.rotate_master",
            serde_json::json!({ "via": "cli", "instance_keys": n }),
        ),
    )
    .await?;
    tx.commit().await?;
    Ok(n)
}

fn write_new_key(path: &Path, encoded: &str) -> Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).with_context(|| {
        format!(
            "creating {} (an existing file is never overwritten)",
            path.display()
        )
    })?;
    file.write_all(encoded.as_bytes())?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    Ok(())
}

pub async fn rotate_instance(
    pool: &db::PgPool,
    master: &vault::MasterKey,
    purpose: Purpose,
) -> Result<u64> {
    let mut tx = pool.begin().await?;
    let n = match purpose {
        Purpose::Auth => db::rotation::rotate_auth_key(&mut tx, master).await?,
        Purpose::Commands => {
            let key = signing::Key::generate()?;
            let private = zeroize::Zeroizing::new(STANDARD.decode(key.to_base64().as_bytes())?);
            let public = key.public().to_bytes();
            db::rotation::rotate_commands_key(&mut tx, master, &private, &public).await?
        }
    };
    db::audit::record(
        &mut *tx,
        &entry(
            "keys.rotate_instance",
            serde_json::json!({ "via": "cli", "purpose": purpose.as_str(), "secrets": n }),
        ),
    )
    .await?;
    tx.commit().await?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use axum::{
        Router,
        body::Body,
        http::{Method, Request, StatusCode, header},
    };
    use http_body_util::BodyExt;
    use serde_json::{Value, json};
    use sqlx::PgPool;
    use tower::ServiceExt;

    use super::*;

    const PW: &str = "correct horse battery staple";
    const SECRET: &[u8] = b"12345678901234567890";
    const SMTP: &[u8] = b"x7#Lq9!vR2@m";

    fn now() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
    }

    async fn app(pool: &PgPool, master: &vault::MasterKey) -> Router {
        let auth = db::instance_keys::load_or_create(pool, master, db::instance_keys::AUTH)
            .await
            .unwrap();
        let commands = http::commands::CommandKeys::throwaway().unwrap();
        api::app(api::AppState::new(pool.clone(), auth, commands))
    }

    async fn call(
        app: &Router,
        method: Method,
        uri: &str,
        cookie: Option<&str>,
        csrf: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, axum::http::HeaderMap, Value) {
        let mut req = Request::builder().method(method).uri(uri);
        if let Some(c) = cookie {
            req = req.header(header::COOKIE, c);
        }
        if let Some(t) = csrf {
            req = req.header("x-csrf-token", t);
        }
        let req = match body {
            Some(b) => req
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(b.to_string())),
            None => req.body(Body::empty()),
        }
        .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        let (parts, body) = res.into_parts();
        let body = body.collect().await.unwrap().to_bytes();
        (
            parts.status,
            parts.headers,
            serde_json::from_slice(&body).unwrap_or(Value::Null),
        )
    }

    fn cookie(headers: &axum::http::HeaderMap) -> String {
        headers
            .get(header::SET_COOKIE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(';').next())
            .unwrap()
            .to_owned()
    }

    /// Ada, an administrator with an authenticator: signing in opens her TOTP
    /// secret with the auth key. Returns her session cookie and CSRF token.
    async fn sign_in(pool: &PgPool, app: &Router) -> (String, String) {
        // A new sign-in in the same 30 seconds is not a replay for this test.
        sqlx::query("update user_totp set last_used_step = null")
            .execute(pool)
            .await
            .unwrap();
        let (status, headers, _) = call(
            app,
            Method::POST,
            "/api/v1/auth/login",
            None,
            None,
            Some(json!({ "email": "ada@example.com", "password": PW })),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED);
        let code = authn::totp::generate(&authn::totp::Secret::from_bytes(SECRET), now());
        let (status, headers, body) = call(
            app,
            Method::POST,
            "/api/v1/auth/mfa/verify",
            Some(&cookie(&headers)),
            None,
            Some(json!({ "code": code.as_str() })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        (
            cookie(&headers),
            body["csrf_token"].as_str().unwrap().to_owned(),
        )
    }

    /// Ada with a confirmed authenticator, and a stored SMTP password.
    async fn setup(pool: &PgPool, master: &vault::MasterKey) {
        let new = model::NewUser::new("ada@example.com", "Ada", "", model::Role::Admin).unwrap();
        let ada = db::users::create(
            &mut pool.acquire().await.unwrap(),
            &new,
            &authn::hash_password(PW).unwrap(),
        )
        .await
        .unwrap();
        let auth = db::instance_keys::load_or_create(pool, master, db::instance_keys::AUTH)
            .await
            .unwrap();
        let sealed = auth.seal(SECRET, ada.id.as_uuid().as_bytes()).unwrap();
        assert!(
            db::mfa::start_enrollment(pool, ada.id, &sealed)
                .await
                .unwrap()
        );
        assert!(db::mfa::confirm(pool, ada.id, 1).await.unwrap());

        let email = model::EmailSettings {
            password_sealed: Some(auth.seal(SMTP, db::settings::EMAIL_PASSWORD_ROW).unwrap()),
            ..Default::default()
        };
        db::settings::set_email(pool, &email).await.unwrap();
    }

    /// Everything opens: signing in with the code, and the SMTP password.
    async fn everything_opens(pool: &PgPool, master: &vault::MasterKey) {
        sign_in(pool, &app(pool, master).await).await;
        let auth = db::instance_keys::load_or_create(pool, master, db::instance_keys::AUTH)
            .await
            .unwrap();
        let sealed = db::settings::email(pool).await.unwrap().password_sealed;
        assert_eq!(
            auth.open(&sealed.unwrap(), db::settings::EMAIL_PASSWORD_ROW)
                .unwrap()
                .as_slice(),
            SMTP
        );
    }

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "outpost-rotate-{}-{}-{name}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[sqlx::test(migrator = "db::MIGRATOR")]
    async fn every_rotation_keeps_everything_open_and_retires_the_old_key(pool: PgPool) {
        let (master, _) = vault::MasterKey::generate().unwrap();
        setup(&pool, &master).await;
        everything_opens(&pool, &master).await;

        // The auth instance key.
        let old_auth = db::instance_keys::load_or_create(&pool, &master, db::instance_keys::AUTH)
            .await
            .unwrap();
        assert_eq!(
            rotate_instance(&pool, &master, Purpose::Auth)
                .await
                .unwrap(),
            2
        );
        everything_opens(&pool, &master).await;
        let (user, secret): (uuid::Uuid, Vec<u8>) =
            sqlx::query_as("select user_id, secret_sealed from user_totp")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(old_auth.open(&secret, user.as_bytes()).is_err());
        let smtp = db::settings::email(&pool).await.unwrap().password_sealed;
        assert!(
            old_auth
                .open(&smtp.unwrap(), db::settings::EMAIL_PASSWORD_ROW)
                .is_err()
        );

        // The master key: the new file is created, never overwritten.
        let file = temp_path("new.key");
        assert_eq!(rotate_master(&pool, &master, &file).await.unwrap(), 1);
        let new_master = crate::keys::load_master_key(&file).unwrap();
        everything_opens(&pool, &new_master).await;
        assert!(matches!(
            db::instance_keys::load_or_create(&pool, &master, db::instance_keys::AUTH).await,
            Err(db::instance_keys::KeyError::WrongMasterKey(_))
        ));
        let again = rotate_master(&pool, &new_master, &file).await.unwrap_err();
        assert!(
            format!("{again:#}").contains("never overwritten"),
            "{again:#}"
        );
        everything_opens(&pool, &new_master).await;
        std::fs::remove_file(&file).unwrap();

        let audit: Vec<(String, Value)> = sqlx::query_as(
            "select action, detail from audit_log where action like 'keys.%' order by at, id",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        let actions: Vec<&str> = audit.iter().map(|(a, _)| a.as_str()).collect();
        assert_eq!(actions, ["keys.rotate_instance", "keys.rotate_master"]);
        assert!(audit.iter().all(|(_, d)| d["via"] == "cli"), "{audit:?}");
    }

    /// Every sealed or wrapped byte the rotations touch.
    async fn snapshot(pool: &PgPool) -> Vec<Option<Vec<u8>>> {
        sqlx::query_scalar(
            "select wrapped_key from instance_keys
             union all select secret_sealed from user_totp
             union all select convert_to(value::text, 'UTF8') from settings",
        )
        .fetch_all(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrator = "db::MIGRATOR")]
    async fn a_failure_midway_changes_nothing(pool: PgPool) {
        let (master, _) = vault::MasterKey::generate().unwrap();
        setup(&pool, &master).await;

        // A TOTP secret that does not open, after Ada's that does.
        let new = model::NewUser::new("zed@example.com", "Zed", "", model::Role::ReadOnly).unwrap();
        let zed = db::users::create(
            &mut pool.acquire().await.unwrap(),
            &new,
            &authn::hash_password(PW).unwrap(),
        )
        .await
        .unwrap();
        sqlx::query("insert into user_totp (user_id, secret_sealed) values ($1, $2)")
            .bind(zed.id.as_uuid())
            .bind(vec![0_u8; 48])
            .execute(&pool)
            .await
            .unwrap();
        let before = snapshot(&pool).await;
        assert!(
            rotate_instance(&pool, &master, Purpose::Auth)
                .await
                .is_err()
        );
        assert_eq!(snapshot(&pool).await, before);

        // An instance key that does not unwrap, after one that does.
        sqlx::query("insert into instance_keys (purpose, wrapped_key) values ('zz', $1)")
            .bind(vec![0_u8; 72])
            .execute(&pool)
            .await
            .unwrap();
        let before = snapshot(&pool).await;
        let file = temp_path("unused.key");
        let err = rotate_master(&pool, &master, &file).await.unwrap_err();
        assert!(format!("{err:#}").contains("delete the unused"), "{err:#}");
        assert_eq!(snapshot(&pool).await, before);
        std::fs::remove_file(&file).unwrap();
        // The old key still opens everything.
        everything_opens(&pool, &master).await;
        let none: Vec<String> =
            sqlx::query_scalar("select action from audit_log where action like 'keys.%'")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert!(none.is_empty(), "{none:?}");
    }
}
