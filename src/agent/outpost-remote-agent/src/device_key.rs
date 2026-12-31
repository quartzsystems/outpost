// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A key that only this device has, for what is kept here on systems that have
//! nothing of their own for that. It is a file that only root can read, in the
//! agent's state, and goes with it. On a Mac the system's keychain keeps it.

use std::io;
#[cfg(any(target_os = "linux", test))]
use std::{fs, path::Path};

use chacha20poly1305::{
    Key, XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit, Payload},
};
use zeroize::Zeroizing;

const NONCE: usize = 24;

pub struct DeviceKey(XChaCha20Poly1305);

fn random<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    Ok(bytes)
}

fn wrong() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "it was not sealed on this device",
    )
}

impl DeviceKey {
    /// The one in the system's keychain, which is made if there is none.
    #[cfg(target_os = "macos")]
    pub fn of_system() -> io::Result<Self> {
        let new = Zeroizing::new(random::<32>()?);
        let key = service::desktops::from_keychain("device-key", &*new)?;
        Self::with(&Zeroizing::new(key))
    }

    /// The one in this directory, which is made if there is none.
    #[cfg(any(target_os = "linux", test))]
    pub fn of(state: &Path) -> io::Result<Self> {
        let file = state.join("device-key");
        let key = match fs::read(&file) {
            Ok(key) => Zeroizing::new(key),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let new = Zeroizing::new(random::<32>()?);
                link::write_private(&file, &*new)?;
                Zeroizing::new(new.to_vec())
            }
            Err(e) => return Err(e),
        };
        Self::with(&key)
    }

    fn with(key: &[u8]) -> io::Result<Self> {
        let key = <[u8; 32]>::try_from(key).map(Zeroizing::new);
        let key = key.map_err(|_| io::Error::other("the device's key is damaged"))?;
        Ok(Self(XChaCha20Poly1305::new(&Key::from(*key))))
    }

    pub fn seal(&self, what: &[u8], bound_to: &[u8]) -> io::Result<Vec<u8>> {
        let nonce = random::<NONCE>()?;
        let with = Payload {
            msg: what,
            aad: bound_to,
        };
        let sealed = self
            .0
            .encrypt(&XNonce::from(nonce), with)
            .map_err(|_| wrong())?;
        Ok(nonce.into_iter().chain(sealed).collect())
    }

    /// Only what was sealed for the same.
    pub fn open(&self, sealed: &[u8], bound_to: &[u8]) -> io::Result<Vec<u8>> {
        let (nonce, sealed) = sealed.split_first_chunk::<NONCE>().ok_or_else(wrong)?;
        let with = Payload {
            msg: sealed,
            aad: bound_to,
        };
        let opened = self.0.decrypt(&XNonce::from(*nonce), with);
        opened.map_err(|_| wrong())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn only_this_device_opens_it_and_only_for_the_same() {
        let state = tempfile::tempdir().unwrap();
        let key = DeviceKey::of(state.path()).unwrap();
        let sealed = key.seal(b"secret", b"anna").unwrap();
        assert!(!sealed.windows(6).any(|w| w == b"secret"));
        assert_ne!(sealed, key.seal(b"secret", b"anna").unwrap());
        let again = DeviceKey::of(state.path()).unwrap();
        assert_eq!(again.open(&sealed, b"anna").unwrap(), b"secret");
        assert!(again.open(&sealed, b"ben").is_err());
        assert!(again.open(&sealed[..10], b"anna").is_err());
        let mut changed = sealed.clone();
        *changed.last_mut().unwrap() ^= 1;
        assert!(again.open(&changed, b"anna").is_err());
        let other = tempfile::tempdir().unwrap();
        let other = DeviceKey::of(other.path()).unwrap();
        assert!(other.open(&sealed, b"anna").is_err());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let about = fs::metadata(state.path().join("device-key")).unwrap();
            assert_eq!(about.permissions().mode() & 0o777, 0o600);
        }
    }
}
