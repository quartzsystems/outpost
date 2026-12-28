// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! An updater that only pretends, for tests and simulated devices.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use patching::State;

use crate::{Failure, Found, Key, Outcome, Setting, UpdateId, Updater, Value, Watch};

#[derive(Default)]
struct Inside {
    updates: Vec<Found>,
    failing: HashMap<String, Failure>,
    source: Option<Failure>,
    settings: BTreeMap<Setting, Value>,
    keys: BTreeSet<Key>,
    foreign: BTreeSet<Key>,
    restart_pending: bool,
    takes: Duration,
    installs: Vec<UpdateId>,
    downloads: Vec<UpdateId>,
    restarts: usize,
    reloads: usize,
    calls_left: Option<u32>,
}

/// A device's updates, and what was done with them.
#[derive(Default)]
pub struct Fake {
    inside: Mutex<Inside>,
}

impl Fake {
    pub fn new(updates: impl IntoIterator<Item = Found>) -> Self {
        let fake = Self::default();
        fake.inside().updates = updates.into_iter().collect();
        fake
    }

    fn inside(&self) -> MutexGuard<'_, Inside> {
        self.inside.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Another update, or another state of one.
    pub fn put(&self, found: Found) {
        let mut inside = self.inside();
        inside.updates.retain(|f| f.update.id != found.update.id);
        inside.updates.push(found);
    }

    /// Makes an update fail to install from now on, or no longer.
    pub fn failing(&self, update: &str, failure: Option<Failure>) {
        let mut inside = self.inside();
        match failure {
            Some(failure) => inside.failing.insert(update.to_owned(), failure),
            None => inside.failing.remove(update),
        };
    }

    /// Makes the source of updates fail from now on, or no longer.
    pub fn source_failing(&self, failure: Option<Failure>) {
        self.inside().source = failure;
    }

    /// How long each download and install takes.
    pub fn takes(&self, time: Duration) {
        self.inside().takes = time;
    }

    /// What was installed, in order; twice if it was twice.
    pub fn installs(&self) -> Vec<UpdateId> {
        self.inside().installs.clone()
    }

    pub fn downloads(&self) -> Vec<UpdateId> {
        self.inside().downloads.clone()
    }

    pub fn restarts(&self) -> usize {
        self.inside().restarts
    }

    pub fn reloads(&self) -> usize {
        self.inside().reloads
    }

    /// The settings and the keys that are there.
    pub fn settings(&self) -> (BTreeMap<Setting, Value>, BTreeSet<Key>) {
        let inside = self.inside();
        (inside.settings.clone(), inside.keys.clone())
    }

    /// Something else's setting in a key.
    pub fn put_foreign(&self, key: Key) {
        let mut inside = self.inside();
        inside.keys.insert(key);
        inside.foreign.insert(key);
    }

    /// Lets so many calls about settings through and fails the rest.
    pub fn fail_after(&self, calls: Option<u32>) {
        self.inside().calls_left = calls;
    }

    fn call(&self) -> Result<MutexGuard<'_, Inside>, Failure> {
        let mut inside = self.inside();
        if let Some(left) = &mut inside.calls_left {
            *left = left
                .checked_sub(1)
                .ok_or_else(|| Failure::new(5, "interrupted"))?;
        }
        Ok(inside)
    }

    fn each(
        &self,
        updates: &[UpdateId],
        watch: &mut dyn Watch,
        act: impl Fn(&mut Inside, &UpdateId) -> Result<Outcome, Failure>,
    ) -> Result<(), Failure> {
        let (source, takes) = {
            let inside = self.inside();
            (inside.source.clone(), inside.takes)
        };
        if let Some(failure) = source {
            return Err(failure);
        }
        for update in updates {
            if !watch.may_start(update) {
                continue;
            }
            if !takes.is_zero() {
                std::thread::sleep(takes);
            }
            let result = act(&mut self.inside(), update);
            watch.finished(update, result);
        }
        Ok(())
    }
}

impl Inside {
    fn needed(&mut self, update: &UpdateId) -> Option<&mut Found> {
        self.updates
            .iter_mut()
            .find(|f| f.update.id == *update && f.state == State::Needed)
    }
}

impl Updater for Fake {
    fn assess(&self) -> Result<Vec<Found>, Failure> {
        let inside = self.inside();
        match &inside.source {
            Some(failure) => Err(failure.clone()),
            None => Ok(inside.updates.clone()),
        }
    }

    fn download(&self, updates: &[UpdateId], watch: &mut dyn Watch) -> Result<(), Failure> {
        self.each(updates, watch, |inside, update| {
            let Some(found) = inside.needed(update) else {
                return Ok(Outcome::NotNeeded);
            };
            found.downloaded = true;
            inside.downloads.push(update.clone());
            Ok(Outcome::Done {
                restart_needed: false,
            })
        })
    }

    fn install(&self, updates: &[UpdateId], watch: &mut dyn Watch) -> Result<(), Failure> {
        self.each(updates, watch, |inside, update| {
            let failure = inside.failing.get(&update.id).cloned();
            let Some(found) = inside.needed(update) else {
                return Ok(Outcome::NotNeeded);
            };
            if let Some(failure) = failure {
                return Err(failure);
            }
            found.downloaded = true;
            let restart_needed = found.update.needs_restart;
            found.state = if restart_needed {
                State::RestartNeeded
            } else {
                State::Installed
            };
            inside.restart_pending |= restart_needed;
            inside.installs.push(update.clone());
            Ok(Outcome::Done { restart_needed })
        })
    }

    fn restart_pending(&self) -> Result<bool, Failure> {
        Ok(self.inside().restart_pending)
    }

    fn restart(&self) -> Result<(), Failure> {
        let mut inside = self.inside();
        inside.restarts += 1;
        inside.restart_pending = false;
        for found in &mut inside.updates {
            if found.state == State::RestartNeeded {
                found.state = State::Installed;
            }
        }
        Ok(())
    }

    fn read(&self, setting: Setting) -> Result<Option<Value>, Failure> {
        Ok(self.call()?.settings.get(&setting).cloned())
    }

    fn write(&self, setting: Setting, value: Option<&Value>) -> Result<(), Failure> {
        let mut inside = self.call()?;
        match value {
            Some(value) => {
                // The outer key comes with the inner one.
                inside.keys.insert(Key::Policy);
                inside.keys.insert(setting.key());
                inside.settings.insert(setting, value.clone());
            }
            None => {
                inside.settings.remove(&setting);
            }
        }
        Ok(())
    }

    fn has_key(&self, key: Key) -> Result<bool, Failure> {
        Ok(self.call()?.keys.contains(&key))
    }

    fn remove_empty_key(&self, key: Key) -> Result<(), Failure> {
        let mut inside = self.call()?;
        let holds_key = key == Key::Policy && inside.keys.contains(&Key::Automatic);
        if !holds_key
            && !inside.foreign.contains(&key)
            && !inside.settings.keys().any(|s| s.key() == key)
        {
            inside.keys.remove(&key);
        }
        Ok(())
    }

    fn reload(&self) -> Result<(), Failure> {
        self.call()?.reloads += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::{Classification, Update};

    struct All(Vec<(UpdateId, Result<Outcome, Failure>)>, Option<UpdateId>);

    impl Watch for All {
        fn may_start(&mut self, update: &UpdateId) -> bool {
            self.1.as_ref() != Some(update)
        }
        fn finished(&mut self, update: &UpdateId, result: Result<Outcome, Failure>) {
            self.0.push((update.clone(), result));
        }
    }

    fn found(id: &str, needs_restart: bool) -> Found {
        Found {
            update: Update {
                id: UpdateId {
                    id: id.into(),
                    revision: 1,
                },
                kb: None,
                title: id.into(),
                classification: Classification::Updates,
                severity: String::new(),
                released: None,
                size: 1,
                needs_restart,
                support_url: String::new(),
            },
            state: State::Needed,
            downloaded: false,
        }
    }

    #[test]
    fn it_does_as_an_updater_would() {
        let all = [
            found("a", false),
            found("b", true),
            found("c", false),
            found("d", false),
        ];
        let ids: Vec<_> = all.iter().map(|f| f.update.id.clone()).collect();
        let fake = Fake::new(all);
        fake.failing("c", Some(Failure::new(1603, "no")));
        let mut watch = All(vec![], Some(ids[3].clone()));
        fake.install(&ids, &mut watch).unwrap();
        fake.install(&ids[..1], &mut watch).unwrap();
        let results: Vec<_> = watch.0.into_iter().map(|(_, r)| r).collect();
        assert_eq!(
            results,
            [
                Ok(Outcome::Done {
                    restart_needed: false
                }),
                Ok(Outcome::Done {
                    restart_needed: true
                }),
                Err(Failure::new(1603, "no")),
                Ok(Outcome::NotNeeded),
            ]
        );
        assert_eq!(fake.installs(), ids[..2]);
        assert!(fake.restart_pending().unwrap());
        fake.restart().unwrap();
        let states: Vec<_> = fake
            .assess()
            .unwrap()
            .into_iter()
            .map(|f| f.state)
            .collect();
        assert_eq!(
            states,
            [
                State::Installed,
                State::Installed,
                State::Needed,
                State::Needed
            ]
        );
    }
}
