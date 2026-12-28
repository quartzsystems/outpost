// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Key rotation, for `outpost keys`. Each function works in the caller's
//! transaction: it rewrites what the old key protected under a new one, then
//! reads back everything it wrote and opens it with the new key, so a commit
//! only follows a rotation that is known to be whole. Nothing here commits.

use model::EmailSettings;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::{Error, command_keys, instance_keys, jobs, settings};

fn corrupt(what: impl std::fmt::Display) -> Error {
    Error::Corrupt(what.to_string())
}

/// Rewraps every instance key, now wrapped by `old`, with `new`. Returns how
/// many there are.
pub async fn rewrap_instance_keys(
    tx: &mut PgConnection,
    old: &vault::MasterKey,
    new: &vault::MasterKey,
) -> Result<u64, Error> {
    let rows =
        sqlx::query!("select purpose, wrapped_key from instance_keys order by purpose for update")
            .fetch_all(&mut *tx)
            .await?;
    let mut probes = Vec::with_capacity(rows.len());
    for r in &rows {
        let owner = vault::instance_key_owner(&r.purpose);
        let key = old.unwrap_key(&r.wrapped_key, &owner).map_err(|_| {
            corrupt(format_args!(
                "the {:?} instance key does not unwrap with the current master key",
                r.purpose
            ))
        })?;
        let wrapped = new.wrap(&key, &owner).map_err(corrupt)?;
        sqlx::query!(
            "update instance_keys set wrapped_key = $2 where purpose = $1",
            r.purpose,
            wrapped
        )
        .execute(&mut *tx)
        .await?;
        probes.push((
            r.purpose.clone(),
            key.seal(b"probe", b"rotation").map_err(corrupt)?,
        ));
    }
    // What was written unwraps with the new key to the same key.
    for (purpose, probe) in probes {
        let wrapped = sqlx::query_scalar!(
            "select wrapped_key from instance_keys where purpose = $1",
            purpose
        )
        .fetch_one(&mut *tx)
        .await?;
        let key = new
            .unwrap_key(&wrapped, &vault::instance_key_owner(&purpose))
            .map_err(|_| {
                corrupt(format_args!(
                    "the rewrapped {purpose:?} key does not unwrap"
                ))
            })?;
        key.open(&probe, b"rotation")
            .map_err(|_| corrupt(format_args!("the rewrapped {purpose:?} key is another key")))?;
    }
    Ok(rows.len() as u64)
}

/// The instance key for `purpose`, locked, with the master key it is wrapped by.
async fn locked_instance_key(
    tx: &mut PgConnection,
    master: &vault::MasterKey,
    purpose: &str,
) -> Result<vault::DataKey, Error> {
    let wrapped = sqlx::query_scalar!(
        "select wrapped_key from instance_keys where purpose = $1 for update",
        purpose
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| corrupt(format_args!("there is no {purpose:?} instance key yet")))?;
    master
        .unwrap_key(&wrapped, &vault::instance_key_owner(purpose))
        .map_err(|_| {
            corrupt(format_args!(
                "the {purpose:?} instance key does not unwrap with the master key"
            ))
        })
}

/// Replaces the `auth` instance key with a new one: reseals every user's TOTP
/// secret and the stored SMTP password. Returns how many were rewritten.
pub async fn rotate_auth_key(
    tx: &mut PgConnection,
    master: &vault::MasterKey,
) -> Result<u64, Error> {
    let old = locked_instance_key(&mut *tx, master, instance_keys::AUTH).await?;
    let new = vault::DataKey::generate().map_err(corrupt)?;
    let count = reseal_totp_secrets(&mut *tx, &old, &new).await?
        + reseal_smtp_password(&mut *tx, &old, &new).await?;
    store_instance_key(tx, master, instance_keys::AUTH, &new).await?;
    Ok(count)
}

/// Replaces the `commands` instance key with a new one, and the key that
/// signs commands with `private` (its public half is `public`). The former
/// signing keys stay, resealed: devices trust the new one only on the word of
/// the one they have. Returns how many secrets were rewritten.
pub async fn rotate_commands_key(
    tx: &mut PgConnection,
    master: &vault::MasterKey,
    private: &[u8],
    public: &[u8],
) -> Result<u64, Error> {
    let old = locked_instance_key(&mut *tx, master, instance_keys::COMMANDS).await?;
    let new = vault::DataKey::generate().map_err(corrupt)?;
    let mut count = reseal_command_keys(&mut *tx, &old, &new).await?;
    count += jobs::reseal(&mut *tx, |id, sealed| {
        let plain = old
            .open(sealed, id.as_bytes())
            .map_err(|_| corrupt(format_args!("the secrets of {id} do not open")))?;
        new.seal(&plain, id.as_bytes()).map_err(corrupt)
    })
    .await?;
    let id = Uuid::now_v7();
    let sealed = new.seal(private, id.as_bytes()).map_err(corrupt)?;
    command_keys::replace(&mut *tx, id, public, &sealed).await?;
    store_instance_key(tx, master, instance_keys::COMMANDS, &new).await?;
    Ok(count)
}

/// Stores a new instance key in the old one's place and reads it back.
async fn store_instance_key(
    tx: &mut PgConnection,
    master: &vault::MasterKey,
    purpose: &str,
    new: &vault::DataKey,
) -> Result<(), Error> {
    let wrapped = master
        .wrap(new, &vault::instance_key_owner(purpose))
        .map_err(corrupt)?;
    sqlx::query!(
        "update instance_keys set wrapped_key = $2 where purpose = $1",
        purpose,
        wrapped
    )
    .execute(&mut *tx)
    .await?;
    let reread = locked_instance_key(&mut *tx, master, purpose).await?;
    let probe = new.seal(b"probe", b"rotation").map_err(corrupt)?;
    reread
        .open(&probe, b"rotation")
        .map_err(|_| corrupt(format_args!("the new {purpose:?} key did not store")))?;
    Ok(())
}

/// The private halves are sealed with their row's id as associated data.
async fn reseal_command_keys(
    tx: &mut PgConnection,
    old: &vault::DataKey,
    new: &vault::DataKey,
) -> Result<u64, Error> {
    let keys = sqlx::query!("select id, sealed from rmm_command_keys for update")
        .fetch_all(&mut *tx)
        .await?;
    for k in &keys {
        let plain = old
            .open(&k.sealed, k.id.as_bytes())
            .map_err(|_| corrupt(format_args!("the command key {} does not open", k.id)))?;
        let sealed = new.seal(&plain, k.id.as_bytes()).map_err(corrupt)?;
        new.open(&sealed, k.id.as_bytes()).map_err(corrupt)?;
        sqlx::query!(
            "update rmm_command_keys set sealed = $2 where id = $1",
            k.id,
            sealed
        )
        .execute(&mut *tx)
        .await?;
    }
    Ok(keys.len() as u64)
}

/// TOTP secrets are sealed with the user id as associated data.
async fn reseal_totp_secrets(
    tx: &mut PgConnection,
    old: &vault::DataKey,
    new: &vault::DataKey,
) -> Result<u64, Error> {
    let rows =
        sqlx::query!("select user_id, secret_sealed from user_totp order by user_id for update")
            .fetch_all(&mut *tx)
            .await?;
    for r in &rows {
        let plain = old
            .open(&r.secret_sealed, r.user_id.as_bytes())
            .map_err(|_| {
                corrupt(format_args!(
                    "the TOTP secret of user {} does not open",
                    r.user_id
                ))
            })?;
        let sealed = new.seal(&plain, r.user_id.as_bytes()).map_err(corrupt)?;
        sqlx::query!(
            "update user_totp set secret_sealed = $2 where user_id = $1",
            r.user_id,
            sealed
        )
        .execute(&mut *tx)
        .await?;
    }
    let written = sqlx::query!("select user_id, secret_sealed from user_totp")
        .fetch_all(&mut *tx)
        .await?;
    for r in &written {
        new.open(&r.secret_sealed, r.user_id.as_bytes())
            .map_err(|_| {
                corrupt(format_args!(
                    "the resealed TOTP secret of user {} does not open",
                    r.user_id
                ))
            })?;
    }
    Ok(rows.len() as u64)
}

/// The SMTP password, if one is stored, is sealed with a fixed row name.
async fn reseal_smtp_password(
    tx: &mut PgConnection,
    old: &vault::DataKey,
    new: &vault::DataKey,
) -> Result<u64, Error> {
    let row = settings::EMAIL_PASSWORD_ROW;
    let mut email: EmailSettings = settings::email_for_update(&mut *tx).await?;
    let Some(sealed) = &email.password_sealed else {
        return Ok(0);
    };
    let plain = old
        .open(sealed, row)
        .map_err(|_| corrupt("the SMTP password does not open"))?;
    email.password_sealed = Some(new.seal(&plain, row).map_err(corrupt)?);
    settings::set_email(&mut *tx, &email).await?;
    let written: EmailSettings = settings::email(&mut *tx).await?;
    written
        .password_sealed
        .as_ref()
        .and_then(|s| new.open(s, row).ok())
        .ok_or_else(|| corrupt("the resealed SMTP password does not open"))?;
    Ok(1)
}
