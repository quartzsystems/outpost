// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Updating an agent: what the server offers is downloaded and verified
//! ([`fetch`]), tried by the agent's supervisor and only then put in the old
//! one's place ([`swap`]). What went wrong is remembered ([`Memory`]).

mod memory;

use std::{
    io,
    path::{Path, PathBuf},
};

use link::http;
use sha2::{Digest, Sha256};
use signing::{
    PublicKey,
    manifest::{MANIFEST_FILE, Manifest, SIGNATURE_FILE, System, Version},
};
use tokio::io::AsyncWriteExt;

pub use memory::{Kind, Memory, Problem};

/// Where a server offers its agents.
const DOWNLOADS: &str = "/download/agent";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Nothing is wrong with the offer; try again later.
    #[error("{0}")]
    Later(String),
    /// The offer is not to be trusted, or not for this agent.
    #[error("{0}")]
    Refused(String),
}

impl From<link::Error> for Error {
    fn from(e: link::Error) -> Self {
        Self::Later(e.to_string())
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Later(format!("storing the update: {e}"))
    }
}

/// The agent signing key this program was built with.
pub fn built_in_key() -> Option<PublicKey> {
    PublicKey::from_base64(env!("OUTPOST_AGENT_KEY")).ok()
}

/// What an agent is and trusts.
#[derive(Debug, Clone)]
pub struct Updater {
    /// `outpost-agent` or `outpost-remote-agent`.
    pub program: &'static str,
    pub system: System,
    pub version: Version,
    /// `None` refuses everything.
    pub key: Option<PublicKey>,
}

async fn small(server_url: &str, file: &str) -> Result<Vec<u8>, Error> {
    let answer = http::get(server_url, &format!("{DOWNLOADS}/{file}")).await?;
    if !answer.status.is_success() {
        return Err(Error::Later(format!(
            "the server answered {} for {file}",
            answer.status.as_u16()
        )));
    }
    Ok(answer.bytes().await?)
}

impl Updater {
    /// Downloads the version the server offers to `to`, if it is newer than
    /// this one and everything about it verifies. Which version it is.
    pub async fn fetch(&self, server_url: &str, to: &Path) -> Result<Version, Error> {
        let refused = |e: signing::Error| Error::Refused(format!("the manifest: {e}"));
        let key = self
            .key
            .as_ref()
            .ok_or_else(|| Error::Refused("this agent was built without a signing key".into()))?;
        let json = small(server_url, MANIFEST_FILE).await?;
        let signature = small(server_url, SIGNATURE_FILE).await?;
        let signature = String::from_utf8_lossy(&signature);
        let manifest = Manifest::verify(&json, &signature, key).map_err(refused)?;
        let binary = manifest.find(self.program, self.system).ok_or_else(|| {
            Error::Refused(format!(
                "the manifest has no {} for {}",
                self.program, self.system
            ))
        })?;
        let version: Version = binary.version.parse().map_err(refused)?;
        if version <= self.version {
            return Err(Error::Refused(format!(
                "{version} is not newer than {}",
                self.version
            )));
        }

        let mut answer = http::get(server_url, &format!("{DOWNLOADS}/{}", binary.file)).await?;
        if !answer.status.is_success() {
            return Err(Error::Later(format!(
                "the server answered {} for {}",
                answer.status.as_u16(),
                binary.file
            )));
        }
        let result = async {
            let mut options = tokio::fs::OpenOptions::new();
            options.write(true).create(true).truncate(true);
            #[cfg(unix)]
            options.mode(0o755);
            let mut file = options.open(to).await?;
            let mut hash = Sha256::new();
            let mut size = 0u64;
            while let Some(part) = answer.part().await? {
                size += part.len() as u64;
                if size > binary.size {
                    break;
                }
                hash.update(&part);
                file.write_all(&part).await?;
            }
            file.sync_all().await?;
            let hash: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
            if size != binary.size || hash != binary.sha256 {
                return Err(Error::Refused(format!(
                    "{} is not the file the manifest describes",
                    binary.file
                )));
            }
            Ok(version)
        }
        .await;
        if result.is_err() {
            let _ = tokio::fs::remove_file(to).await;
        }
        result
    }
}

fn beside(program: &Path, suffix: &str) -> PathBuf {
    let mut name = program.as_os_str().to_owned();
    name.push(suffix);
    // Windows runs only what ends in .exe.
    name.push(std::env::consts::EXE_SUFFIX);
    name.into()
}

/// Where the new version of `program` waits and is tried.
pub fn staged(program: &Path) -> PathBuf {
    beside(program, ".new")
}

/// Where the version before the present one is kept.
pub fn kept(program: &Path) -> PathBuf {
    beside(program, ".old")
}

/// Puts the staged version in the program's place and keeps the old one. Both
/// may be running.
pub fn swap(program: &Path) -> io::Result<()> {
    let (new, old) = (staged(program), kept(program));
    match std::fs::remove_file(&old) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    std::fs::rename(program, &old)?;
    std::fs::rename(&new, program).inspect_err(|_| {
        let _ = std::fs::rename(&old, program);
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn swapping_keeps_the_old_version() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("agent");
        std::fs::write(&program, "1").unwrap();
        // Nothing staged: nothing changes.
        assert!(swap(&program).is_err());
        assert_eq!(std::fs::read_to_string(&program).unwrap(), "1");
        for version in ["2", "3"] {
            std::fs::write(staged(&program), version).unwrap();
            swap(&program).unwrap();
        }
        assert_eq!(std::fs::read_to_string(&program).unwrap(), "3");
        assert_eq!(std::fs::read_to_string(kept(&program)).unwrap(), "2");
        assert!(!staged(&program).exists());
    }
}
