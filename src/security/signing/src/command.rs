// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

use crate::{Error, Key, PublicKey, SIGNATURE_LEN, framed, sha256};

/// First in every signed command; see [`Handshake`](crate::Handshake).
const CONTEXT: &str = "outpost command v1";

/// What a server may have a device do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Purpose {
    /// Run a task.
    Job,
    /// Open a terminal.
    Terminal,
    /// Trust another command key from now on.
    CommandKey,
    /// Install updates as this policy says, or no longer.
    UpdatePolicy,
    /// Join a remote desktop session with this viewer.
    RemoteSession,
    /// Restart, during a remote desktop session.
    Restart,
    /// Forget what a technician stored to sign in with.
    ForgetCredentials,
    /// Remove Outpost from the device.
    Uninstall,
}

impl Purpose {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Job => "job",
            Self::Terminal => "terminal",
            Self::CommandKey => "command key",
            Self::UpdatePolicy => "update policy",
            Self::RemoteSession => "remote session",
            Self::Restart => "restart",
            Self::ForgetCredentials => "forget credentials",
            Self::Uninstall => "uninstall",
        }
    }
}

/// What the server signs with its command key, so that a device does nothing
/// merely because it arrived over its connection.
#[derive(Debug, Clone, Copy)]
pub struct Command<'a> {
    pub purpose: Purpose,
    pub device_id: &'a str,
    /// Of the run, the session or the order, or the policy's version; empty for a new key.
    pub id: &'a str,
    /// By the device's clock, in seconds since 1970.
    pub expires_at: i64,
    /// Exactly what is to be run or opened, the policy or the new key.
    pub content: &'a [u8],
}

impl Command<'_> {
    fn message(&self) -> Vec<u8> {
        framed(&[
            CONTEXT.as_bytes(),
            self.purpose.as_str().as_bytes(),
            self.device_id.as_bytes(),
            self.id.as_bytes(),
            &self.expires_at.to_be_bytes(),
            &sha256(self.content),
        ])
    }

    pub fn sign(&self, key: &Key) -> [u8; SIGNATURE_LEN] {
        key.sign(&self.message())
    }

    /// Whether `key` signed this and it is still good at `now`.
    pub fn verify(&self, key: &PublicKey, signature: &[u8], now: i64) -> Result<(), Error> {
        key.verify(&self.message(), signature)?;
        if now > self.expires_at {
            return Err(Error::Expired);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn a_command_is_bound_to_every_part_and_ends() {
        let key = Key::generate().unwrap();
        let c = Command {
            purpose: Purpose::Job,
            device_id: "0192f0c4",
            id: "0192f0c5",
            expires_at: 1000,
            content: b"echo hello",
        };
        let signature = c.sign(&key);
        let public = key.public();
        assert_eq!(c.verify(&public, &signature, 1000), Ok(()));
        assert_eq!(c.verify(&public, &signature, 1001), Err(Error::Expired));
        for wrong in [
            Command {
                purpose: Purpose::Terminal,
                ..c
            },
            Command {
                device_id: "0192f0c5",
                ..c
            },
            Command {
                id: "0192f0c6",
                ..c
            },
            Command {
                expires_at: 2000,
                ..c
            },
            Command {
                content: b"echo hellO",
                ..c
            },
        ] {
            assert_eq!(
                wrong.verify(&public, &signature, 0),
                Err(Error::BadSignature),
                "{wrong:?}"
            );
        }
        let other = Key::generate().unwrap().public();
        assert_eq!(c.verify(&other, &signature, 0), Err(Error::BadSignature));
        assert!(c.verify(&public, &[], 0).is_err());
    }
}
