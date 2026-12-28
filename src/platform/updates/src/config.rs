// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Taking over what the system's updater does by itself, and giving it back
//! exactly as it was.
//!
//! What the settings were is written down once, before the first is changed,
//! and only deleted when all of them are back. What Outpost set last is in a
//! file of its own, so that a setting someone else changed since is noticed.

use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
};

use patching::SystemConfiguration;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{Failure, Updater};

/// What the settings were before Outpost changed any.
const BEFORE: &str = "windows-update-before.json";
/// What Outpost last set them to.
const SET: &str = "windows-update-set.json";

const FORMAT: u32 = 1;

/// Where settings are kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Key {
    /// `SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate`.
    Policy,
    /// `AU` in it.
    Automatic,
}

impl Key {
    /// The inner one first, as they are to be removed.
    pub const ALL: [Self; 2] = [Self::Automatic, Self::Policy];
}

/// What Outpost sets of Windows Update.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Setting {
    /// Switches automatic updating off.
    NoAutoUpdate,
    /// How automatic updating goes about it.
    AutoUpdateOptions,
    /// Leaves a device alone while someone is signed in.
    NoAutoReboot,
    /// Keeps people from the updater's page.
    NoUserAccess,
}

impl Setting {
    pub const ALL: [Self; 4] = [
        Self::NoAutoUpdate,
        Self::AutoUpdateOptions,
        Self::NoAutoReboot,
        Self::NoUserAccess,
    ];

    pub const fn key(self) -> Key {
        match self {
            Self::NoUserAccess => Key::Policy,
            _ => Key::Automatic,
        }
    }

    /// The registry's name for it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::NoAutoUpdate => "NoAutoUpdate",
            Self::AutoUpdateOptions => "AUOptions",
            Self::NoAutoReboot => "NoAutoRebootWithLoggedOnUsers",
            Self::NoUserAccess => "SetDisableUXWUAccess",
        }
    }

    /// What it has to be. Nothing at all is what lets Windows do as usual.
    fn wanted(self, system: SystemConfiguration) -> Option<Value> {
        // Windows heeds "no restart while someone is signed in" only when it
        // installs on a schedule, which is option 4.
        let scheduled = system.auto_update && !system.auto_reboot;
        match self {
            Self::NoAutoUpdate if !system.auto_update => Some(Value::number(1)),
            Self::NoAutoUpdate if scheduled => Some(Value::number(0)),
            Self::AutoUpdateOptions if scheduled => Some(Value::number(4)),
            Self::NoAutoReboot if !system.auto_reboot => Some(Value::number(1)),
            Self::NoUserAccess if !system.user_can_check => Some(Value::number(1)),
            _ => None,
        }
    }
}

/// A value of the registry, whatever it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Value {
    /// The registry's number for its type.
    pub kind: u32,
    pub data: Vec<u8>,
}

impl Value {
    /// `REG_DWORD`.
    const NUMBER: u32 = 4;

    pub fn number(n: u32) -> Self {
        Self {
            kind: Self::NUMBER,
            data: n.to_le_bytes().to_vec(),
        }
    }
}

type Values = BTreeMap<Setting, Option<Value>>;
/// What Outpost left there, or may have: anything else is someone else's.
type Set = BTreeMap<Setting, Vec<Option<Value>>>;

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Before {
    format: u32,
    /// The keys that were there.
    keys: Vec<Key>,
    values: Values,
}

/// What came of applying a configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Applied {
    pub changed: bool,
    /// Settings someone else holds to another value, such as a domain. They
    /// are left alone.
    pub held: Vec<Setting>,
}

/// Where in an agent's directory everything about updates is, those files
/// among it. The installer looks there, too.
pub fn record_directory(state: &Path) -> PathBuf {
    state.join("updates")
}

/// The files that say how to give the updater back.
#[derive(Debug, Clone)]
pub struct Record {
    dir: PathBuf,
}

impl Record {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// Whether Outpost has taken over, and not given back all of it.
    pub fn exists(&self) -> bool {
        self.dir.join(BEFORE).exists()
    }

    /// Makes the updater behave as `system` says. Doing so again changes
    /// nothing, and puts nothing right that someone else changed.
    pub fn apply(
        &self,
        updater: &dyn Updater,
        system: SystemConfiguration,
    ) -> Result<Applied, Failure> {
        if read::<Before>(&self.dir.join(BEFORE))?.is_none() {
            let mut before = Before {
                format: FORMAT,
                keys: Vec::new(),
                values: Values::new(),
            };
            for key in Key::ALL {
                if updater.has_key(key)? {
                    before.keys.push(key);
                }
            }
            for setting in Setting::ALL {
                before.values.insert(setting, updater.read(setting)?);
            }
            // One left from an earlier time says nothing about now.
            remove(&self.dir.join(SET))?;
            write(&self.dir, BEFORE, &before)?;
        }

        let mut set: Set = read(&self.dir.join(SET))?.unwrap_or_default();
        // Interrupted the last time, perhaps before the updater was told.
        let unsettled = set.values().any(|ours| ours.len() > 1);
        let mut applied = Applied::default();
        let mut changes = Vec::new();
        for setting in Setting::ALL {
            let now = updater.read(setting)?;
            let wanted = setting.wanted(system);
            if now == wanted {
                set.insert(setting, vec![wanted]);
            } else if set.get(&setting).is_some_and(|ours| !ours.contains(&now)) {
                applied.held.push(setting);
            } else {
                // Both, until it is known to have changed.
                set.insert(setting, vec![now, wanted.clone()]);
                changes.push((setting, wanted));
            }
        }
        write(&self.dir, SET, &set)?;
        applied.changed = unsettled || !changes.is_empty();
        for (setting, wanted) in changes {
            updater.write(setting, wanted.as_ref())?;
            set.insert(setting, vec![wanted]);
        }
        if applied.changed {
            updater.reload()?;
            write(&self.dir, SET, &set)?;
        }
        Ok(applied)
    }

    /// Puts everything back as it was, and forgets it. Without a record there
    /// is nothing to do; `false` says so. May be run again after it was
    /// interrupted.
    pub fn restore(&self, updater: &dyn Updater) -> Result<bool, Failure> {
        let path = self.dir.join(BEFORE);
        let Some(before) = read::<Before>(&path)? else {
            return Ok(false);
        };
        for (setting, was) in &before.values {
            if updater.read(*setting)? != *was {
                updater.write(*setting, was.as_ref())?;
            }
        }
        for key in Key::ALL {
            if !before.keys.contains(&key) {
                updater.remove_empty_key(key)?;
            }
        }
        updater.reload()?;
        remove(&self.dir.join(SET))?;
        remove(&path)?;
        Ok(true)
    }
}

fn read<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, Failure> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| Failure::new(0, format!("{}: {e}", path.display()))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// So that after a crash there is all of the file or none of it.
fn write(dir: &Path, name: &str, what: &impl Serialize) -> Result<(), Failure> {
    let bytes = serde_json::to_vec(what).map_err(|e| Failure::new(0, e.to_string()))?;
    let new = dir.join(format!("{name}.new"));
    let mut file = fs::File::create(&new)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&new, dir.join(name))?;
    #[cfg(unix)]
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::fake::Fake;

    const fn system(
        user_can_check: bool,
        auto_update: bool,
        auto_reboot: bool,
    ) -> SystemConfiguration {
        SystemConfiguration {
            user_can_check,
            auto_update,
            auto_reboot,
        }
    }
    const USUAL: SystemConfiguration = system(true, false, false);

    fn text(s: &str) -> Value {
        Value {
            kind: 1,
            data: s.as_bytes().to_vec(),
        }
    }

    /// Every way the settings may have been, put back from every configuration.
    #[test]
    fn whatever_was_there_comes_back() {
        for was in [
            None,
            Some(Value::number(0)),
            Some(Value::number(1)),
            Some(text("odd")),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let fake = Fake::new([]);
            if was.is_some() {
                for setting in Setting::ALL {
                    fake.write(setting, was.as_ref()).unwrap();
                }
            }
            let before = fake.settings();
            let record = Record::new(dir.path());
            for n in 0..8 {
                let s = system(n & 1 != 0, n & 2 != 0, n & 4 != 0);
                assert_eq!(record.apply(&fake, s).unwrap().held, []);
                for setting in Setting::ALL {
                    assert_eq!(fake.read(setting).unwrap(), setting.wanted(s));
                }
                assert!(!record.apply(&fake, s).unwrap().changed);
            }
            assert!(record.exists());
            assert!(record.restore(&fake).unwrap());
            assert_eq!(fake.settings(), before);
            assert!(!record.exists());
            assert!(!record.restore(&fake).unwrap());
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        }
    }

    #[test]
    fn a_key_that_holds_something_else_stays() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Fake::new([]);
        let record = Record::new(dir.path());
        record.apply(&fake, USUAL).unwrap();
        fake.put_foreign(Key::Policy);
        record.restore(&fake).unwrap();
        assert!(fake.has_key(Key::Policy).unwrap());
        assert!(!fake.has_key(Key::Automatic).unwrap());
    }

    #[test]
    fn what_someone_else_holds_is_left_alone_and_told() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Fake::new([]);
        let record = Record::new(dir.path());
        record.apply(&fake, USUAL).unwrap();
        // As a domain does every hour and a half.
        let theirs = Value::number(0);
        fake.write(Setting::NoAutoUpdate, Some(&theirs)).unwrap();
        for _ in 0..2 {
            let applied = record.apply(&fake, USUAL).unwrap();
            assert_eq!(applied.held, [Setting::NoAutoUpdate]);
            assert!(!applied.changed);
            assert_eq!(
                fake.read(Setting::NoAutoUpdate).unwrap(),
                Some(theirs.clone())
            );
        }
        // Once they let go of it by setting the same, it is no longer held.
        fake.write(Setting::NoAutoUpdate, Some(&Value::number(1)))
            .unwrap();
        assert_eq!(record.apply(&fake, USUAL).unwrap(), Applied::default());
        record.restore(&fake).unwrap();
        assert_eq!(fake.read(Setting::NoAutoUpdate).unwrap(), None);
    }

    /// Stops each of the updater's calls in turn, and runs it again.
    #[test]
    fn being_interrupted_anywhere_loses_nothing() {
        for stop_after in 0..40 {
            let dir = tempfile::tempdir().unwrap();
            let fake = Fake::new([]);
            fake.write(Setting::NoAutoReboot, Some(&Value::number(0)))
                .unwrap();
            let before = fake.settings();
            let record = Record::new(dir.path());
            fake.fail_after(Some(stop_after));
            let _ = record.apply(&fake, USUAL);
            fake.fail_after(None);
            // With another policy by then, too: nothing of ours looks foreign.
            for s in [system(false, true, false), USUAL] {
                fake.fail_after(Some(stop_after));
                let _ = record.apply(&fake, s);
                fake.fail_after(None);
                let applied = record.apply(&fake, system(true, true, true)).unwrap();
                assert_eq!(applied.held, [], "{stop_after}");
            }
            fake.fail_after(Some(stop_after));
            let _ = record.restore(&fake);
            fake.fail_after(None);
            let _ = record.restore(&fake).unwrap();
            assert_eq!(fake.settings(), before, "{stop_after}");
            assert!(!record.exists());
        }
    }
}
