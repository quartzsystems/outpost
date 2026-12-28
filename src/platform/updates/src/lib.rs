// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The operating system's updater: what it says the device needs, having it
//! download and install what is chosen, whether it waits for a restart, and
//! the settings that say what it does by itself.
//!
//! Everything goes through [`Updater`]. Windows has one, over the Windows
//! Update Agent and whatever source the device already uses; elsewhere
//! [`system`] has none, yet. [`fake::Fake`] stands in for it in tests and in
//! simulated devices. All calls block, some of them for an hour.

mod config;
#[cfg(any(test, feature = "fake"))]
pub mod fake;
#[cfg(windows)]
mod windows;

use std::{fmt, sync::Arc, time::Duration};

pub use config::{Applied, Key, Record, Setting, Value, record_directory};
pub use patching::{Classification, Kb, State};

/// The updater of the system this runs on, if Outpost can work with it.
pub fn system() -> Option<Arc<dyn Updater>> {
    #[cfg(windows)]
    return Some(Arc::new(windows::Windows::new()));
    #[cfg(not(windows))]
    None
}

/// What names an update: who made it gives it an id, and a number to each
/// change of it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct UpdateId {
    /// On Windows a UUID, in small letters.
    pub id: String,
    pub revision: i32,
}

impl fmt::Display for UpdateId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} r{}", self.id, self.revision)
    }
}

/// What is known of an update, wherever it is installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    pub id: UpdateId,
    pub kb: Option<Kb>,
    pub title: String,
    pub classification: Classification,
    /// Such as "Critical"; empty if its maker gave none.
    pub severity: String,
    /// In seconds since 1970.
    pub released: Option<i64>,
    /// In bytes, at most.
    pub size: u64,
    /// Whether installing it may need a restart.
    pub needs_restart: bool,
    /// The page about it, or empty.
    pub support_url: String,
}

/// An update, and how it stands on this device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub update: Update,
    pub state: State,
    /// Whether it is there to be installed.
    pub downloaded: bool,
}

/// What the updater gave as its reason.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{text}")]
pub struct Failure {
    /// The system's own; 0 if it gave none.
    pub code: i32,
    pub text: String,
}

impl Failure {
    pub fn new(code: i32, text: impl Into<String>) -> Self {
        Self {
            code,
            text: text.into(),
        }
    }
}

impl From<std::io::Error> for Failure {
    fn from(error: std::io::Error) -> Self {
        Self::new(error.raw_os_error().unwrap_or(0), error.to_string())
    }
}

/// What became of an update that was to be downloaded or installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Done {
        /// It is not in effect before the device restarts.
        restart_needed: bool,
    },
    /// The device has no need of it, or not any longer.
    NotNeeded,
}

/// Follows updates being downloaded or installed, one after the other.
pub trait Watch {
    /// Asked before each. `false` passes it over.
    fn may_start(&mut self, update: &UpdateId) -> bool;
    /// Told after each that was started.
    fn finished(&mut self, update: &UpdateId, result: Result<Outcome, Failure>);
}

/// An operating system's updater.
pub trait Updater: Send + Sync + 'static {
    /// Asks the device's source which updates it needs and has. Installs
    /// nothing.
    fn assess(&self) -> Result<Vec<Found>, Failure>;

    /// Fetches these, to be installed later. Fails as a whole only if nothing
    /// could be started.
    fn download(&self, updates: &[UpdateId], watch: &mut dyn Watch) -> Result<(), Failure>;

    /// Installs these, fetching what is not there. Never restarts the device.
    fn install(&self, updates: &[UpdateId], watch: &mut dyn Watch) -> Result<(), Failure>;

    /// Whether the system waits for a restart. Cheap enough to ask often.
    fn restart_pending(&self) -> Result<bool, Failure>;

    /// Restarts the device, at once.
    fn restart(&self) -> Result<(), Failure>;

    /// A setting as it is; `None` if it is not set.
    fn read(&self, setting: Setting) -> Result<Option<Value>, Failure>;

    /// Changes a setting, or removes it.
    fn write(&self, setting: Setting, value: Option<&Value>) -> Result<(), Failure>;

    /// Whether the place settings are kept in is there.
    fn has_key(&self, key: Key) -> Result<bool, Failure>;

    /// Removes such a place if nothing is in it.
    fn remove_empty_key(&self, key: Key) -> Result<(), Failure>;

    /// Has the updater take up changed settings.
    fn reload(&self) -> Result<(), Failure>;

    /// How long it is reasonable to wait for an assessment.
    fn patience(&self) -> Duration {
        Duration::from_secs(3600)
    }
}
