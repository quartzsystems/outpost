// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

use std::fmt;

use crate::{Error, Key, PublicKey, SIGNATURE_LEN};

/// Bytes in the server's challenge.
pub const CHALLENGE_LEN: usize = 32;

/// First in every signed handshake, so a signature made for one purpose is
/// never valid for another.
const CONTEXT: &str = "outpost agent handshake v1";

/// Which of a device's two agents is speaking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    /// `outpost-agent`.
    Rmm,
    /// `outpost-remote-agent`.
    Remote,
}

impl Role {
    pub const ALL: [Self; 2] = [Self::Rmm, Self::Remote];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Rmm => "rmm",
            Self::Remote => "remote",
        }
    }

    /// The agent's program name.
    pub const fn program(self) -> &'static str {
        match self {
            Self::Rmm => "outpost-agent",
            Self::Remote => "outpost-remote-agent",
        }
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A random challenge for one connection.
pub fn challenge() -> Result<[u8; CHALLENGE_LEN], Error> {
    let mut bytes = [0u8; CHALLENGE_LEN];
    getrandom::fill(&mut bytes).map_err(|_| Error::Random)?;
    Ok(bytes)
}

/// What an agent signs to prove it holds the device's key. The host is the one
/// the agent connected to, so a server that was reached under another name
/// cannot pass the signature on to the real one.
#[derive(Debug, Clone, Copy)]
pub struct Handshake<'a> {
    pub challenge: &'a [u8],
    pub device_id: &'a str,
    pub role: Role,
    pub host: &'a str,
}

impl Handshake<'_> {
    /// Every part is preceded by its length, so no two handshakes share bytes.
    fn message(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(160);
        for part in [
            CONTEXT.as_bytes(),
            self.challenge,
            self.device_id.as_bytes(),
            self.role.as_str().as_bytes(),
            self.host.as_bytes(),
        ] {
            out.extend((part.len() as u64).to_be_bytes());
            out.extend(part);
        }
        out
    }

    pub fn sign(&self, key: &Key) -> [u8; SIGNATURE_LEN] {
        key.sign(&self.message())
    }

    pub fn verify(&self, key: &PublicKey, signature: &[u8]) -> Result<(), Error> {
        key.verify(&self.message(), signature)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn a_handshake_is_bound_to_every_part() {
        let key = Key::generate().unwrap();
        let nonce = challenge().unwrap();
        let other = challenge().unwrap();
        assert_ne!(nonce, other);
        let h = Handshake {
            challenge: &nonce,
            device_id: "0192f0c4",
            role: Role::Rmm,
            host: "outpost.example.com",
        };
        let signature = h.sign(&key);
        let public = key.public();
        assert_eq!(h.verify(&public, &signature), Ok(()));
        for wrong in [
            Handshake {
                challenge: &other,
                ..h
            },
            Handshake {
                device_id: "0192f0c5",
                ..h
            },
            Handshake {
                role: Role::Remote,
                ..h
            },
            Handshake {
                host: "evil.example.com",
                ..h
            },
            // The same bytes, split elsewhere.
            Handshake {
                device_id: "0192f0c4r",
                ..h
            },
        ] {
            assert_eq!(
                wrong.verify(&public, &signature),
                Err(Error::BadSignature),
                "{wrong:?}"
            );
        }
        // A plain signature over the same text is not a handshake.
        assert!(h.verify(&public, &key.sign(&nonce)).is_err());
    }
}
