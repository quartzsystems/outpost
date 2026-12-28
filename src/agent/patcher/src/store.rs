// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What must outlive the agent: the policy it goes by, what it found, and
//! the installs that began.

use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::{self, Write as _},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use updates::Found;
use wire::{Message as _, UpdateReportPart};

use crate::{plan::Wanted, report};

/// What is remembered of the device beside its updates. Times are in seconds
/// since 1970, 0 for never.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    /// The last assessment that worked, and the last that began.
    pub assessed_at: i64,
    pub tried_at: i64,
    /// The last that did not work, if none did since.
    pub failed_at: i64,
    pub error_code: i32,
    pub error: String,
    pub restart_pending_since: i64,
    /// When Outpost last restarted the device for its updates.
    pub restarted_at: i64,
    /// When it gave the system's updater back.
    pub restored_at: i64,
    /// Updates the policy is to install.
    pub wanted: BTreeMap<String, Wanted>,
}

/// An install that began.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Begun {
    /// Of this attempt.
    pub id: String,
    /// The run that asked for it; empty for the policy.
    pub run: String,
    /// `wire::UpdateDetails`, encoded: what is told of it does not depend on
    /// finding it again.
    pub details: Vec<u8>,
    /// In milliseconds since 1970.
    pub at: i64,
}

#[derive(Debug, Clone)]
pub struct Store {
    directory: PathBuf,
}

const KEPT: &str = "kept.json";
const FOUND: &str = "found";
const POLICY: &str = "policy";
const BEGUN: &str = "begun.json";

impl Store {
    pub fn open(directory: PathBuf) -> io::Result<Self> {
        fs::create_dir_all(&directory)?;
        Ok(Self { directory })
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    fn json<T: DeserializeOwned + Default>(&self, name: &str) -> io::Result<T> {
        match fs::read(self.directory.join(name)) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(T::default()),
            Err(e) => Err(e),
        }
    }

    /// What was kept; from the beginning if that cannot be read.
    pub fn kept(&self) -> Kept {
        self.json(KEPT).unwrap_or_else(|e| {
            tracing::warn!(error = %e, "cannot read what was known of the updates");
            Kept::default()
        })
    }

    pub fn keep(&self, kept: &Kept) {
        let written = serde_json::to_vec(kept)
            .map_err(io::Error::from)
            .and_then(|bytes| link::write_private(&self.directory.join(KEPT), &bytes));
        if let Err(e) = written {
            tracing::warn!(error = %e, "cannot note what is known of the updates");
        }
    }

    pub fn found(&self) -> Option<Vec<Found>> {
        let bytes = fs::read(self.directory.join(FOUND)).ok()?;
        let all = UpdateReportPart::decode(&*bytes).ok()?;
        Some(all.updates.iter().filter_map(report::read).collect())
    }

    pub fn keep_found(&self, found: &[Found]) {
        let all = UpdateReportPart {
            updates: found.iter().map(report::update).collect(),
            ..UpdateReportPart::default()
        };
        let file = self.directory.join(FOUND);
        if let Err(e) = link::write_private(&file, &all.encode_to_vec()) {
            tracing::warn!(error = %e, "cannot note which updates there are");
        }
    }

    /// The policy as the server sent it.
    pub fn policy(&self) -> Option<wire::UpdatePolicy> {
        let bytes = fs::read(self.directory.join(POLICY)).ok()?;
        wire::UpdatePolicy::decode(&*bytes).ok()
    }

    pub fn keep_policy(&self, policy: Option<&wire::UpdatePolicy>) -> io::Result<()> {
        let file = self.directory.join(POLICY);
        match policy {
            Some(p) => link::write_private(&file, &p.encode_to_vec()),
            None => match fs::remove_file(file) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            },
        }
    }

    /// The installs that began and of which nobody was told how they ended.
    pub fn begun(&self) -> Vec<Begun> {
        self.json(BEGUN).unwrap_or_else(|e| {
            tracing::error!(error = %e, "cannot read which updates were being installed");
            Vec::new()
        })
    }

    /// It is on the disk when this returns, or an error is.
    pub fn note_begun(&self, begun: &[Begun]) -> io::Result<()> {
        let file = self.directory.join(BEGUN);
        let new = self.directory.join(format!("{BEGUN}.new"));
        let bytes = serde_json::to_vec(begun)?;
        let mut out = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&new)?;
        out.write_all(&bytes)?;
        out.sync_all()?;
        drop(out);
        fs::rename(&new, &file)?;
        #[cfg(unix)]
        fs::File::open(&self.directory)?.sync_all()?;
        Ok(())
    }
}
