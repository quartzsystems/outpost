// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Ed25519 signatures: a device's key, which proves who it is to the server,
//! the server's command key, which proves to a device what it is told to do, and
//! the agent signing key, which vouches for the agents a server offers.
//!
//! - A **device key** is made on the device by the installer and never leaves
//!   it. Both agents sign the server's challenge with it ([`Handshake`]).
//! - The **command key** is made by the server. It signs every job, every
//!   terminal and every remote session a device is to open ([`Command`]).
//! - The **agent signing key** is held by the release process, never by a
//!   server. It signs the [`manifest`] that lists the agent binaries.

mod command;
mod handshake;
mod key;
pub mod manifest;

pub use command::{Command, Purpose};
pub use handshake::{CHALLENGE_LEN, Handshake, Role, SessionKey, challenge, host_of};
pub use key::{Key, PUBLIC_KEY_LEN, PublicKey, SIGNATURE_LEN, sha256, sha256_hex};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("a key is 32 bytes encoded as base64")]
    MalformedKey,
    #[error("a signature is 64 bytes encoded as base64")]
    MalformedSignature,
    #[error("the signature is not valid")]
    BadSignature,
    #[error("it has expired")]
    Expired,
    #[error("the manifest cannot be read: {0}")]
    MalformedManifest(String),
    #[error("the system's random number generator failed")]
    Random,
}

/// Bytes to sign: every part is preceded by its length, so no two lists of
/// parts share them.
fn framed(parts: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(160);
    for part in parts {
        out.extend((part.len() as u64).to_be_bytes());
        out.extend(*part);
    }
    out
}
