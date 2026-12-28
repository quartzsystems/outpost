// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

use std::fmt;

use base64::{Engine, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::Error;

pub const PUBLIC_KEY_LEN: usize = 32;
pub const SIGNATURE_LEN: usize = 64;

/// A private Ed25519 key: a device's, or the agent signing key.
pub struct Key(SigningKey);

impl Key {
    pub fn generate() -> Result<Self, Error> {
        let mut seed = Zeroizing::new([0u8; 32]);
        getrandom::fill(seed.as_mut()).map_err(|_| Error::Random)?;
        Ok(Self(SigningKey::from_bytes(&seed)))
    }

    /// Reads what [`Key::to_base64`] wrote; surrounding white space is ignored.
    pub fn from_base64(text: &str) -> Result<Self, Error> {
        let bytes = Zeroizing::new(
            STANDARD
                .decode(text.trim())
                .map_err(|_| Error::MalformedKey)?,
        );
        let seed: &[u8; 32] = bytes
            .as_slice()
            .try_into()
            .map_err(|_| Error::MalformedKey)?;
        Ok(Self(SigningKey::from_bytes(seed)))
    }

    /// The secret itself: only for the file that holds it.
    pub fn to_base64(&self) -> Zeroizing<String> {
        Zeroizing::new(STANDARD.encode(Zeroizing::new(self.0.to_bytes()).as_slice()))
    }

    pub fn public(&self) -> PublicKey {
        PublicKey(self.0.verifying_key())
    }

    pub fn sign(&self, message: &[u8]) -> [u8; SIGNATURE_LEN] {
        self.0.sign(message).to_bytes()
    }
}

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Key(<redacted>, public {})", self.public())
    }
}

/// The public half of a [`Key`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PublicKey(VerifyingKey);

impl PublicKey {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        let bytes: &[u8; PUBLIC_KEY_LEN] = bytes.try_into().map_err(|_| Error::MalformedKey)?;
        let key = VerifyingKey::from_bytes(bytes).map_err(|_| Error::MalformedKey)?;
        // A key of small order verifies signatures nobody made.
        if key.is_weak() {
            return Err(Error::MalformedKey);
        }
        Ok(Self(key))
    }

    pub fn from_base64(text: &str) -> Result<Self, Error> {
        let bytes = STANDARD
            .decode(text.trim())
            .map_err(|_| Error::MalformedKey)?;
        Self::from_bytes(&bytes)
    }

    pub fn to_bytes(&self) -> [u8; PUBLIC_KEY_LEN] {
        self.0.to_bytes()
    }

    pub fn verify(&self, message: &[u8], signature: &[u8]) -> Result<(), Error> {
        let signature = Signature::from_slice(signature).map_err(|_| Error::MalformedSignature)?;
        self.0
            .verify_strict(message, &signature)
            .map_err(|_| Error::BadSignature)
    }
}

/// As base64.
impl fmt::Display for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&STANDARD.encode(self.to_bytes()))
    }
}

/// The SHA-256 of `bytes`.
pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// The SHA-256 of `bytes`, in lower-case hexadecimal.
pub fn sha256_hex(bytes: &[u8]) -> String {
    use fmt::Write;
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn keys_round_trip_and_sign() {
        let key = Key::generate().unwrap();
        let again = Key::from_base64(&format!(" {}\n", *key.to_base64())).unwrap();
        assert_eq!(again.public(), key.public());
        let public = PublicKey::from_base64(&key.public().to_string()).unwrap();
        let signature = key.sign(b"hello");
        assert_eq!(public.verify(b"hello", &signature), Ok(()));
        assert_eq!(
            public.verify(b"hellO", &signature),
            Err(Error::BadSignature)
        );
        assert_eq!(
            public.verify(b"hello", &signature[..63]),
            Err(Error::MalformedSignature)
        );
        let other = Key::generate().unwrap().public();
        assert_eq!(other.verify(b"hello", &signature), Err(Error::BadSignature));
    }

    #[test]
    fn malformed_and_weak_keys_are_refused() {
        for bad in ["", "abc", "AAAA"] {
            assert!(Key::from_base64(bad).is_err(), "{bad}");
            assert!(PublicKey::from_base64(bad).is_err(), "{bad}");
        }
        // The identity point: every message would verify.
        let mut identity = [0u8; 32];
        identity[0] = 1;
        assert_eq!(PublicKey::from_bytes(&identity), Err(Error::MalformedKey));
    }

    #[test]
    fn debug_shows_no_secret() {
        let key = Key::generate().unwrap();
        assert!(!format!("{key:?}").contains(key.to_base64().as_str()));
    }

    #[test]
    fn sha256_is_hexadecimal() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
