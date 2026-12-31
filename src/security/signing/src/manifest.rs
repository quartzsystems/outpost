// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The signed list of agent binaries a server offers.
//!
//! `manifest.json` names each binary with its version, size and SHA-256;
//! `manifest.sig` is the agent signing key's signature over the exact bytes of
//! that file, in base64.

use std::{fmt, str::FromStr};

use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};

use crate::{Error, Key, PublicKey, sha256_hex};

pub const MANIFEST_FILE: &str = "manifest.json";
pub const SIGNATURE_FILE: &str = "manifest.sig";

/// First in what is signed, so the signature is good for nothing else.
const CONTEXT: &[u8] = b"outpost agent manifest v1\n";

/// The operating systems agents run on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum System {
    Windows,
    Macos,
    Linux,
}

impl System {
    pub const ALL: [Self; 3] = [Self::Windows, Self::Macos, Self::Linux];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Macos => "macos",
            Self::Linux => "linux",
        }
    }

    /// The one architecture agents are built for on this system.
    pub const fn arch(self) -> &'static str {
        match self {
            Self::Macos => "universal",
            Self::Windows | Self::Linux => "x86_64",
        }
    }

    /// The system this program runs on; `None` where there are no agents.
    pub const fn current() -> Option<Self> {
        if cfg!(windows) {
            Some(Self::Windows)
        } else if cfg!(target_os = "macos") {
            Some(Self::Macos)
        } else if cfg!(target_os = "linux") {
            Some(Self::Linux)
        } else {
            None
        }
    }
}

impl fmt::Display for System {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for System {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, ()> {
        Self::ALL.into_iter().find(|v| v.as_str() == s).ok_or(())
    }
}

/// `MAJOR.MINOR.PATCH`, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u64, pub u64, pub u64);

impl FromStr for Version {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self, Error> {
        let bad = || Error::MalformedManifest(format!("'{s}' is not a version"));
        let mut parts = s.split('.').map(|p| {
            if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
                return Err(bad());
            }
            p.parse::<u64>().map_err(|_| bad())
        });
        let mut next = || parts.next().unwrap_or_else(|| Err(bad()));
        let version = Self(next()?, next()?, next()?);
        if parts.next().is_some() {
            return Err(bad());
        }
        Ok(version)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// One binary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Binary {
    /// One of [`PROGRAMS`] or [`PACKAGES`].
    pub program: String,
    pub system: System,
    pub arch: String,
    pub version: String,
    /// Its name in the directory the manifest is in.
    pub file: String,
    pub size: u64,
    pub sha256: String,
}

impl Binary {
    /// Whether `bytes` are this binary.
    pub fn matches(&self, bytes: &[u8]) -> bool {
        bytes.len() as u64 == self.size && sha256_hex(bytes) == self.sha256
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub version: String,
    pub binaries: Vec<Binary>,
}

/// The programs a manifest lists, those of them that there are.
pub const PROGRAMS: [&str; 4] = [
    "outpost-agent",
    "outpost-remote-agent",
    "outpost-setup",
    "outpost-viewer",
];

/// The viewer as each system's own installers have it: what it is called here,
/// for which system, and how its file ends.
pub const PACKAGES: [(&str, System, &str); 3] = [
    ("outpost-viewer-deb", System::Linux, "deb"),
    ("outpost-viewer-rpm", System::Linux, "rpm"),
    ("outpost-viewer-dmg", System::Macos, "dmg"),
];

/// All that a manifest may list.
pub fn all() -> impl Iterator<Item = (&'static str, System)> {
    let programs = System::ALL
        .into_iter()
        .flat_map(|system| PROGRAMS.map(|program| (program, system)));
    programs.chain(PACKAGES.map(|(program, system, _)| (program, system)))
}

/// The file name of `program` for `system`, for example
/// `outpost-agent-windows-x86_64.exe`.
pub fn file_name(program: &str, system: System) -> String {
    let package = PACKAGES
        .iter()
        .find(|(name, on, _)| (*name, *on) == (program, system));
    if let Some((name, _, ending)) = package {
        let program = name.trim_end_matches(ending).trim_end_matches('-');
        return format!("{program}-{system}-{}.{ending}", system.arch());
    }
    let extension = if system == System::Windows {
        ".exe"
    } else {
        ""
    };
    format!("{program}-{system}-{}{extension}", system.arch())
}

impl Manifest {
    /// Parses without checking any signature: only for a server, which serves
    /// the files but vouches for nothing.
    pub fn parse(json: &[u8]) -> Result<Self, Error> {
        let manifest: Self =
            serde_json::from_slice(json).map_err(|e| Error::MalformedManifest(e.to_string()))?;
        manifest.version.parse::<Version>()?;
        for b in &manifest.binaries {
            b.version.parse::<Version>()?;
            // The name becomes part of a path and an address.
            let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
            if !b.file.chars().all(plain) || b.file.starts_with('.') {
                return Err(Error::MalformedManifest(format!("file name '{}'", b.file)));
            }
        }
        Ok(manifest)
    }

    /// Checks `signature` (the contents of `manifest.sig`) over `json` and
    /// only then reads it.
    pub fn verify(json: &[u8], signature: &str, key: &PublicKey) -> Result<Self, Error> {
        let signature = STANDARD
            .decode(signature.trim())
            .map_err(|_| Error::MalformedSignature)?;
        key.verify(&signed(json), &signature)?;
        Self::parse(json)
    }

    pub fn find(&self, program: &str, system: System) -> Option<&Binary> {
        self.binaries
            .iter()
            .find(|b| b.program == program && b.system == system && b.arch == system.arch())
    }

    /// As written to `manifest.json`.
    pub fn to_json(&self) -> Result<Vec<u8>, Error> {
        let mut json =
            serde_json::to_vec_pretty(self).map_err(|e| Error::MalformedManifest(e.to_string()))?;
        json.push(b'\n');
        Ok(json)
    }
}

fn signed(json: &[u8]) -> Vec<u8> {
    [CONTEXT, json].concat()
}

/// The contents of `manifest.sig` for a `manifest.json` of these bytes.
pub fn sign(json: &[u8], key: &Key) -> String {
    format!("{}\n", STANDARD.encode(key.sign(&signed(json))))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn manifest() -> Manifest {
        Manifest {
            version: "1.2.3".to_owned(),
            binaries: vec![Binary {
                program: "outpost-agent".to_owned(),
                system: System::Linux,
                arch: "x86_64".to_owned(),
                version: "1.2.3".to_owned(),
                file: file_name("outpost-agent", System::Linux),
                size: 3,
                sha256: sha256_hex(b"abc"),
            }],
        }
    }

    #[test]
    fn only_a_correctly_signed_manifest_is_read() {
        let key = Key::generate().unwrap();
        let json = manifest().to_json().unwrap();
        let signature = sign(&json, &key);
        let read = Manifest::verify(&json, &signature, &key.public()).unwrap();
        assert_eq!(read, manifest());

        let mut changed = json.clone();
        changed[20] ^= 1;
        assert_eq!(
            Manifest::verify(&changed, &signature, &key.public()),
            Err(Error::BadSignature)
        );
        let other = Key::generate().unwrap();
        assert_eq!(
            Manifest::verify(&json, &signature, &other.public()),
            Err(Error::BadSignature)
        );
        assert_eq!(
            Manifest::verify(&json, "not base64!", &key.public()),
            Err(Error::MalformedSignature)
        );
    }

    #[test]
    fn binaries_are_found_and_compared() {
        let m = manifest();
        let b = m.find("outpost-agent", System::Linux).unwrap();
        assert!(b.matches(b"abc"));
        assert!(!b.matches(b"abd"));
        assert!(!b.matches(b"abcd"));
        assert!(m.find("outpost-agent", System::Windows).is_none());
        assert_eq!(
            file_name("outpost-setup", System::Windows),
            "outpost-setup-windows-x86_64.exe"
        );
        assert_eq!(
            file_name("outpost-viewer-deb", System::Linux),
            "outpost-viewer-linux-x86_64.deb"
        );
        assert_eq!(
            file_name("outpost-setup", System::Macos),
            "outpost-setup-macos-universal"
        );
    }

    #[test]
    fn a_file_name_cannot_leave_the_directory() {
        for bad in ["../x", "a/b", "a\\b", "..", ".hidden"] {
            let mut m = manifest();
            m.binaries[0].file = bad.to_owned();
            assert!(Manifest::parse(&m.to_json().unwrap()).is_err(), "{bad}");
        }
    }

    #[test]
    fn versions_compare_by_number() {
        let v = |s: &str| s.parse::<Version>().unwrap();
        assert!(v("0.10.0") > v("0.9.9"));
        assert!(v("1.0.0") > v("0.99.99"));
        assert_eq!(v("1.2.3").to_string(), "1.2.3");
        for bad in ["", "1", "1.2", "1.2.3.4", "1.2.x", "1.2.-3", "+1.2.3"] {
            assert!(bad.parse::<Version>().is_err(), "{bad}");
        }
    }
}
