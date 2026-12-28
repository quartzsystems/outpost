// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Signing what devices are told to do. A device does nothing merely because
//! it arrived over its connection: that may end at a proxy in front of
//! Outpost.

use std::sync::Arc;

use base64::{Engine, engine::general_purpose::STANDARD};
use http::agents::Peer;
use model::AgentKind;
use signing::{Command, Key, PublicKey, Purpose, SIGNATURE_LEN};
use uuid::Uuid;
use wire::command_refused;

use crate::{Rmm, deliver::Deliver, metrics::clean_to};

/// The instance's command key, those it had before, and the key that seals
/// them and the values of secret parameters.
#[derive(Clone)]
pub struct CommandKeys(Arc<Inner>);

struct Inner {
    seal: vault::DataKey,
    current: Key,
    former: Vec<Key>,
}

/// Why the command keys cannot be used.
#[derive(Debug, thiserror::Error)]
pub enum KeyError {
    #[error(transparent)]
    Db(#[from] db::Error),
    #[error("the stored command key does not open")]
    Damaged,
    #[error("making the command key failed")]
    Failed,
}

/// What is sealed of a private key.
fn private(key: &Key) -> Result<Vec<u8>, KeyError> {
    STANDARD
        .decode(key.to_base64().as_bytes())
        .map_err(|_| KeyError::Failed)
}

fn opened(seal: &vault::DataKey, stored: &db::command_keys::Stored) -> Result<Key, KeyError> {
    let private = seal
        .open(&stored.sealed, stored.id.as_bytes())
        .map_err(|_| KeyError::Damaged)?;
    let key = Key::from_base64(&STANDARD.encode(&*private)).map_err(|_| KeyError::Damaged)?;
    if key.public().to_bytes() != *stored.public_key {
        return Err(KeyError::Damaged);
    }
    Ok(key)
}

impl CommandKeys {
    /// Keys that are stored nowhere, for tests.
    pub fn throwaway() -> Result<Self, KeyError> {
        Ok(Self(Arc::new(Inner {
            seal: vault::DataKey::generate().map_err(|_| KeyError::Failed)?,
            current: Key::generate().map_err(|_| KeyError::Failed)?,
            former: Vec::new(),
        })))
    }

    /// Opens the instance's keys with `seal`, the `commands` instance key,
    /// and makes the first one on the first start.
    pub async fn load(pool: &db::PgPool, seal: vault::DataKey) -> Result<Self, KeyError> {
        db::command_keys::forget_unused(pool).await?;
        let mut stored = db::command_keys::all(pool).await?;
        if stored.first().is_none_or(|k| k.retired) {
            let key = Key::generate().map_err(|_| KeyError::Failed)?;
            let id = Uuid::now_v7();
            let sealed = seal
                .seal(&private(&key)?, id.as_bytes())
                .map_err(|_| KeyError::Failed)?;
            db::command_keys::create_first(pool, id, &key.public().to_bytes(), &sealed).await?;
            stored = db::command_keys::all(pool).await?;
        }
        let mut keys = stored
            .iter()
            .map(|k| opened(&seal, k))
            .collect::<Result<Vec<_>, _>>()?;
        if keys.is_empty() {
            return Err(KeyError::Damaged);
        }
        let former = keys.split_off(1);
        let current = keys.pop().ok_or(KeyError::Damaged)?;
        Ok(Self(Arc::new(Inner {
            seal,
            current,
            former,
        })))
    }

    pub fn public(&self) -> PublicKey {
        self.0.current.public()
    }

    /// The key that seals and opens the values of secret parameters.
    pub fn seal(&self) -> &vault::DataKey {
        &self.0.seal
    }

    pub fn sign(&self, command: &Command<'_>) -> Vec<u8> {
        command.sign(&self.0.current).to_vec()
    }

    /// The signature that makes a device which trusts `trusted` trust the
    /// current key. `None` if this instance never had that one.
    fn introduce(
        &self,
        trusted: &[u8],
        device_id: &str,
        expires_at: i64,
    ) -> Option<[u8; SIGNATURE_LEN]> {
        let former = self.0.former.iter();
        let key = former
            .chain([&self.0.current])
            .find(|k| k.public().to_bytes() == *trusted)?;
        Some(
            Command {
                purpose: Purpose::CommandKey,
                device_id,
                id: "",
                expires_at,
                content: &self.public().to_bytes(),
            }
            .sign(key),
        )
    }
}

impl Rmm {
    /// A device said which key it takes commands from. If that is not the
    /// present one it is sent that, on the word of the one it has.
    pub(crate) async fn command_key_trusted(
        &self,
        peer: Peer,
        trusted: &[u8],
    ) -> Result<(), db::Error> {
        let present = self.command_keys.public().to_bytes();
        if *trusted == present {
            db::command_keys::trusted(&self.pool, peer.device, trusted).await?;
            // Now it takes what waits for it.
            let _ = self.deliveries.send(Deliver::Device(peer.device));
            self.tell_watched(peer.device);
            self.send_update_policies(&[peer.device], true).await?;
            return Ok(());
        }
        let expires_at = peer.until(wire::COMMAND_GOOD_FOR);
        let signature = if trusted.is_empty() {
            Vec::new()
        } else {
            let device = peer.device.to_string();
            let Some(signature) = self.command_keys.introduce(trusted, &device, expires_at) else {
                tracing::warn!(
                    device = %peer.device,
                    "a device takes commands from a key this instance does not have; \
                     install its agent again"
                );
                return Ok(());
            };
            // Kept for as long as this device needs it.
            db::command_keys::trusted(&self.pool, peer.device, trusted).await?;
            signature.to_vec()
        };
        self.agents.say(
            peer.device,
            AgentKind::Rmm,
            wire::CommandKey {
                public_key: present.to_vec(),
                expires_at,
                signature,
            },
        );
        Ok(())
    }

    /// Writes what a device refused to do to the audit log, where people see
    /// it.
    pub(crate) async fn command_refused(
        &self,
        peer: Peer,
        refused: &wire::CommandRefused,
    ) -> Result<(), db::Error> {
        let command = match refused.purpose() {
            command_refused::Purpose::Job => "task",
            command_refused::Purpose::Terminal => "terminal",
            command_refused::Purpose::CommandKey => "command key",
            command_refused::Purpose::UpdatePolicy => "update policy",
            command_refused::Purpose::Unspecified => "unknown",
        };
        db::audit::record(
            &self.pool,
            &db::audit::Entry {
                actor_id: None,
                company_id: Some(peer.company),
                action: "device.command_refused",
                resource_type: "device",
                resource_id: Some(peer.device.as_uuid()),
                ip: None,
                detail: serde_json::json!({
                    "command": command,
                    "id": clean_to(&refused.id, 36),
                    "reason": clean_to(&refused.reason, 500),
                }),
            },
        )
        .await?;
        if refused.purpose() == command_refused::Purpose::Job
            && let Ok(run) = refused.id.parse()
        {
            self.run_refused(peer, run, &refused.reason).await?;
        }
        if refused.purpose() == command_refused::Purpose::Terminal
            && let Ok(id) = refused.id.parse()
        {
            let reason = clean_to(&refused.reason, 300);
            self.terminals.refused(peer.device, id, &reason);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use sqlx::PgPool;

    use super::*;

    fn seal() -> (vault::MasterKey, String) {
        let (key, text) = vault::MasterKey::generate().unwrap();
        (key, text.to_string())
    }

    async fn load(pool: &PgPool, master: &vault::MasterKey) -> Result<CommandKeys, KeyError> {
        let seal = db::instance_keys::load_or_create(pool, master, db::instance_keys::COMMANDS)
            .await
            .unwrap();
        CommandKeys::load(pool, seal).await
    }

    async fn device(pool: &PgPool) -> model::DeviceId {
        let conn = &mut *pool.acquire().await.unwrap();
        let company = db::companies::create(conn, &model::NewCompany::new("Acme", None).unwrap())
            .await
            .unwrap()
            .id;
        let address = model::Address::new(model::AddressInput {
            name: "HQ",
            address_1: "1 Main St",
            ..Default::default()
        })
        .unwrap();
        let site = db::sites::create(conn, company, &address).await.unwrap().id;
        let id = Uuid::now_v7();
        sqlx::query(
            "insert into rmm_devices (id, company_id, site_id, name, friendly_name,
                                      machine_id_hash, public_key, server_host, os_family,
                                      device_type)
             values ($1, $2, $3, 'a', 'a', $4, $4, 'outpost.example.com', 'linux', 'server')",
        )
        .bind(id)
        .bind(company.as_uuid())
        .bind(site.as_uuid())
        .bind(vec![1u8; 32])
        .execute(&mut *conn)
        .await
        .unwrap();
        model::DeviceId::from_uuid(id)
    }

    #[sqlx::test(migrator = "db::MIGRATOR")]
    async fn a_rotated_key_is_introduced_by_the_one_before(pool: PgPool) {
        let (master, _) = seal();
        let first = load(&pool, &master).await.unwrap();
        let again = load(&pool, &master).await.unwrap();
        assert_eq!(first.public(), again.public());

        // A device still trusts the first key when it is replaced.
        let device = device(&pool).await;
        let trusted = first.public().to_bytes();
        db::command_keys::trusted(&pool, device, &trusted)
            .await
            .unwrap();
        let next = Key::generate().unwrap();
        let mut tx = pool.begin().await.unwrap();
        let resealed = db::rotation::rotate_commands_key(
            &mut tx,
            &master,
            &private(&next).unwrap(),
            &next.public().to_bytes(),
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(resealed, 1);
        let rotated = load(&pool, &master).await.unwrap();
        assert_eq!(rotated.public(), next.public());

        let signature = rotated.introduce(&trusted, "device", 100).unwrap();
        let new = next.public().to_bytes();
        let command = Command {
            purpose: Purpose::CommandKey,
            device_id: "device",
            id: "",
            expires_at: 100,
            content: &new,
        };
        assert_eq!(command.verify(&first.public(), &signature, 0), Ok(()));
        let stranger = Key::generate().unwrap().public().to_bytes();
        assert!(rotated.introduce(&stranger, "device", 100).is_none());

        // Once no device trusts it, it is gone.
        db::command_keys::trusted(&pool, device, &new)
            .await
            .unwrap();
        let later = load(&pool, &master).await.unwrap();
        assert!(later.introduce(&trusted, "device", 100).is_none());
    }
}
