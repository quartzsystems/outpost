// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Who this device is: `device.toml`, written by the installer.

use std::{fs, io, path::Path};

use serde::{Deserialize, Serialize};
use signing::Key;

use crate::Error;

/// The device's identity. Its private key is made on the device and stays
/// there.
pub struct Identity {
    /// Where the server is, such as `https://outpost.example.com`.
    pub server_url: String,
    pub device_id: String,
    pub key: Key,
}

#[derive(Serialize, Deserialize)]
struct File {
    server_url: String,
    device_id: String,
    private_key: String,
}

impl Identity {
    pub fn load(path: &Path) -> Result<Self, Error> {
        let err = |reason: String| Error::Identity {
            path: path.display().to_string(),
            reason,
        };
        let text = fs::read_to_string(path).map_err(|e| err(e.to_string()))?;
        Self::parse(&text).map_err(err)
    }

    /// Reads the text of a file, or says what is wrong with it.
    pub fn parse(text: &str) -> Result<Self, String> {
        // A parser's message would quote the file, and with it the key.
        let file: File = toml::from_str(text).map_err(|_| "it cannot be read".to_owned())?;
        Ok(Self {
            key: Key::from_base64(&file.private_key).map_err(|e| e.to_string())?,
            server_url: file.server_url,
            device_id: file.device_id,
        })
    }

    /// Replaces the file as a whole. On Windows the directory's access list
    /// protects it.
    pub fn save(&self, path: &Path) -> Result<(), Error> {
        let err = |reason: String| Error::Identity {
            path: path.display().to_string(),
            reason,
        };
        let text = toml::to_string(&File {
            server_url: self.server_url.clone(),
            device_id: self.device_id.clone(),
            private_key: self.key.to_base64().to_string(),
        })
        .map_err(|e| err(e.to_string()))?;
        write_private(path, text.as_bytes()).map_err(|e| err(e.to_string()))
    }
}

/// Writes a file only its owner can read, so that it is always there whole:
/// first beside it, then in its place.
pub fn write_private(path: &Path, contents: &[u8]) -> io::Result<()> {
    use io::Write;

    // Both agents may write the same file at the same time.
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{}.tmp", std::process::id()));
    let beside = Path::new(&name);
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = (|| {
        let mut file = options.open(beside)?;
        file.write_all(contents)?;
        file.sync_all()?;
        drop(file);
        fs::rename(beside, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(beside);
    }
    written
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn an_identity_is_kept_whole_and_private() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("device.toml");
        let mut identity = Identity {
            server_url: "https://outpost.example.com".into(),
            device_id: "0190a0a0-0000-7000-8000-000000000000".into(),
            key: Key::generate().unwrap(),
        };
        identity.save(&path).unwrap();
        identity.server_url = "https://new.example.com".into();
        identity.save(&path).unwrap();
        let read = Identity::load(&path).unwrap();
        assert_eq!(read.server_url, "https://new.example.com");
        assert_eq!(read.device_id, identity.device_id);
        assert_eq!(read.key.public(), identity.key.public());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn a_broken_file_is_refused_without_quoting_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("device.toml");
        assert!(Identity::load(&path).is_err());
        fs::write(&path, "private_key = \"c2VjcmV0\n").unwrap();
        let error = Identity::load(&path).err().unwrap().to_string();
        assert!(!error.contains("c2VjcmV0"), "{error}");
    }
}
