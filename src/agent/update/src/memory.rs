// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What an agent remembers across restarts.

use std::{
    fs, io,
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use signing::manifest::Version;

/// How long a version that failed is left alone.
const TRY_AGAIN: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// It did not come up; the old version runs again.
    RolledBack,
    /// It did not verify, or was older.
    Refused,
}

/// An update that did not happen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    pub kind: Kind,
    pub version: String,
    pub reason: String,
    /// Seconds since 1970.
    pub at: u64,
    /// Whether the server has been told.
    pub reported: bool,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct File {
    /// The version that last completed a handshake, and when.
    connected_version: String,
    connected_at: u64,
    problem: Option<Problem>,
}

/// One agent's memory, a small file beside its log. Its supervisor and its
/// worker both use it, never at the same time for the same thing.
#[derive(Debug, Clone)]
pub struct Memory(pub PathBuf);

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Memory {
    /// One that cannot be read is as good as none.
    fn read(&self) -> File {
        fs::read(&self.0)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn change(&self, f: impl FnOnce(&mut File)) -> io::Result<()> {
        let mut file = self.read();
        f(&mut file);
        link::write_private(&self.0, &serde_json::to_vec(&file)?)
    }

    /// Notes that this version completed a handshake.
    pub fn connected(&self, version: Version) -> io::Result<()> {
        self.change(|file| {
            file.connected_version = version.to_string();
            file.connected_at = now();
        })
    }

    /// The version that last completed a handshake since the last
    /// [`forget_connection`](Self::forget_connection).
    pub fn last_connected(&self) -> Option<String> {
        Some(self.read().connected_version).filter(|v| !v.is_empty())
    }

    pub fn forget_connection(&self) -> io::Result<()> {
        if self.last_connected().is_none() {
            return Ok(());
        }
        self.change(|file| {
            file.connected_version.clear();
            file.connected_at = 0;
        })
    }

    /// Notes an update that did not happen. The same one again is no news.
    pub fn problem(&self, kind: Kind, version: &str, reason: &str) -> io::Result<()> {
        self.change(|file| {
            let known = file
                .problem
                .as_ref()
                .is_some_and(|p| p.kind == kind && p.version == version && p.reason == reason);
            file.problem = Some(Problem {
                kind,
                version: version.to_owned(),
                reason: reason.to_owned(),
                at: now(),
                reported: known && file.problem.as_ref().is_some_and(|p| p.reported),
            });
        })
    }

    /// The problem the server has not been told of, which it is now.
    pub fn take_unreported(&self) -> io::Result<Option<Problem>> {
        let Some(problem) = self.read().problem.filter(|p| !p.reported) else {
            return Ok(None);
        };
        self.change(|file| {
            if let Some(p) = &mut file.problem {
                p.reported = true;
            }
        })?;
        Ok(Some(problem))
    }

    /// Whether `version` failed too recently to try it again.
    pub fn failed_recently(&self, version: &str) -> bool {
        self.read().problem.is_some_and(|p| {
            p.version == version && now().saturating_sub(p.at) < TRY_AGAIN.as_secs()
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn problems_are_reported_once_and_kept_from_happening_again_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let memory = Memory(dir.path().join("agent.json"));
        assert_eq!(memory.take_unreported().unwrap(), None);
        memory
            .problem(Kind::RolledBack, "2.0.0", "no handshake")
            .unwrap();
        assert!(memory.failed_recently("2.0.0"));
        assert!(!memory.failed_recently("2.0.1"));
        let problem = memory.take_unreported().unwrap().unwrap();
        assert_eq!(problem.version, "2.0.0");
        assert_eq!(memory.take_unreported().unwrap(), None);
        memory
            .problem(Kind::RolledBack, "2.0.0", "no handshake")
            .unwrap();
        assert_eq!(memory.take_unreported().unwrap(), None);
        memory
            .problem(Kind::Refused, "2.0.1", "bad signature")
            .unwrap();
        assert!(memory.take_unreported().unwrap().is_some());

        memory
            .change(|f| f.problem.as_mut().unwrap().at -= TRY_AGAIN.as_secs())
            .unwrap();
        assert!(!memory.failed_recently("2.0.1"));
    }

    #[test]
    fn a_connection_is_remembered_until_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let memory = Memory(dir.path().join("agent.json"));
        memory.forget_connection().unwrap();
        memory.connected(Version(1, 2, 3)).unwrap();
        assert_eq!(memory.last_connected().unwrap(), "1.2.3");
        memory.forget_connection().unwrap();
        assert_eq!(memory.last_connected(), None);
        fs::write(&memory.0, "not json").unwrap();
        assert_eq!(memory.last_connected(), None);
    }
}
