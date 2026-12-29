// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

use std::fmt;

use crate::{Error, Key, PublicKey, SIGNATURE_LEN, framed};

/// Bytes in the server's challenge.
pub const CHALLENGE_LEN: usize = 32;

/// First in every signed handshake, so a signature made for one purpose is
/// never valid for another.
const CONTEXT: &str = "outpost agent handshake v1";

/// Which of a device's two agents is speaking, and on what.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    /// `outpost-agent`.
    Rmm,
    /// `outpost-remote-agent`.
    Remote,
    /// `outpost-agent`, on the connection of one terminal.
    Terminal,
    /// `outpost-remote-agent`, on the connection of one remote session.
    RemoteSession,
}

impl Role {
    /// Those with a connection that stays.
    pub const ALL: [Self; 2] = [Self::Rmm, Self::Remote];

    /// Where on the server its connection is opened.
    pub const fn path(self) -> &'static str {
        match self {
            Self::Rmm => "/api/v1/rmm/agent",
            Self::Remote => "/api/v1/remote/agent",
            Self::Terminal => "/api/v1/rmm/agent/terminal",
            Self::RemoteSession => "/api/v1/remote/agent/session",
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Rmm => "rmm",
            Self::Remote => "remote",
            Self::Terminal => "terminal",
            Self::RemoteSession => "remote session",
        }
    }

    /// The agent's program name.
    pub const fn program(self) -> &'static str {
        match self {
            Self::Rmm | Self::Terminal => "outpost-agent",
            Self::Remote | Self::RemoteSession => "outpost-remote-agent",
        }
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The host a server URL names, as it is signed: in lower case, with its port
/// unless that is the scheme's own. `None` if there is none.
pub fn host_of(url: &str) -> Option<String> {
    let lower = url.trim().to_ascii_lowercase();
    let (rest, port) = if let Some(rest) = lower.strip_prefix("https://") {
        (rest, ":443")
    } else {
        (lower.strip_prefix("http://")?, ":80")
    };
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.strip_suffix(port).unwrap_or(host);
    (!host.is_empty() && !host.contains('@')).then(|| host.to_owned())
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
    fn message(&self) -> Vec<u8> {
        framed(&[
            CONTEXT.as_bytes(),
            self.challenge,
            self.device_id.as_bytes(),
            self.role.as_str().as_bytes(),
            self.host.as_bytes(),
        ])
    }

    pub fn sign(&self, key: &Key) -> [u8; SIGNATURE_LEN] {
        key.sign(&self.message())
    }

    pub fn verify(&self, key: &PublicKey, signature: &[u8]) -> Result<(), Error> {
        key.verify(&self.message(), signature)
    }
}

/// First in what a device signs of its half of a session's key exchange.
const SESSION_CONTEXT: &str = "outpost remote session key v1";

/// A device's word that a key for one remote session is its own: whoever is in
/// between cannot put another in its place.
#[derive(Debug, Clone, Copy)]
pub struct SessionKey<'a> {
    pub session_id: &'a str,
    /// The viewer's half, as the signed order had it.
    pub viewer: &'a [u8],
    pub device: &'a [u8],
}

impl SessionKey<'_> {
    fn message(&self) -> Vec<u8> {
        framed(&[
            SESSION_CONTEXT.as_bytes(),
            self.session_id.as_bytes(),
            self.viewer,
            self.device,
        ])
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
    fn hosts_are_read_from_urls() {
        for (url, host) in [
            ("https://Outpost.Example.com/", Some("outpost.example.com")),
            (
                "https://outpost.example.com:443",
                Some("outpost.example.com"),
            ),
            (
                "https://outpost.example.com:8443/x",
                Some("outpost.example.com:8443"),
            ),
            ("http://127.0.0.1:8090", Some("127.0.0.1:8090")),
            ("https://[2001:db8::1]:8443", Some("[2001:db8::1]:8443")),
            ("ftp://x", None),
            ("https://", None),
            ("https://a@b", None),
        ] {
            assert_eq!(host_of(url).as_deref(), host, "{url}");
        }
    }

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
