// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The virtual machines on this device, when it is a hypervisor: asked of
//! what runs them, locally and with the rights the agent has.
//!
//! The whole list takes the hypervisor a moment to make. So it is asked for
//! only when something that costs next to nothing to look at has changed, and
//! every hour.

#[cfg(any(windows, test))]
mod hyper_v;
#[cfg(any(target_os = "linux", test))]
mod proxmox;

use facts::Hypervisor;
use wire::Guest;

/// What each kind of hypervisor answers.
trait Source: Send {
    /// Is another text whenever a virtual machine is there, gone or in
    /// another state.
    fn glance(&mut self) -> Result<String, String>;
    fn list(&mut self) -> Result<Vec<Guest>, String>;
    /// Finds out more about a few of those in `list`, where that takes asking
    /// each of them. Whether it did.
    fn ask_some(&mut self, _list: &mut [Guest]) -> bool {
        false
    }
}

fn source(kind: Hypervisor) -> Option<Box<dyn Source>> {
    match kind {
        #[cfg(target_os = "linux")]
        Hypervisor::Proxmox => Some(Box::new(proxmox::Proxmox::here())),
        #[cfg(windows)]
        Hypervisor::HyperV => Some(Box::new(hyper_v::HyperV)),
        #[allow(unreachable_patterns)]
        _ => None,
    }
}

struct Known {
    kind: Hypervisor,
    source: Box<dyn Source>,
    glanced: Option<String>,
    list: Vec<Guest>,
}

impl Known {
    fn look(&mut self, whole: bool) -> Result<Option<Vec<Guest>>, String> {
        let glanced = self.source.glance()?;
        let mut new = false;
        if whole || self.glanced.as_ref() != Some(&glanced) {
            self.list = self.source.list()?;
            // What changed since is seen the next time.
            self.glanced = Some(glanced);
            new = true;
        }
        new |= self.source.ask_some(&mut self.list);
        Ok(new.then(|| self.list.clone()))
    }
}

/// Looks after this device's virtual machines. What it does may take a while.
#[derive(Default)]
pub struct Guests(Option<Known>);

impl Guests {
    /// All of them, if there is something new to tell or `whole` is set.
    /// `None` also while this device is no hypervisor. `Err` says why the
    /// hypervisor gave no answer.
    pub fn look(&mut self, whole: bool) -> Result<Option<Vec<Guest>>, String> {
        let kind = facts::hypervisor();
        if self.0.as_ref().map(|k| k.kind) != kind {
            self.0 = kind.and_then(|kind| {
                Some(Known {
                    kind,
                    source: source(kind)?,
                    glanced: None,
                    list: Vec::new(),
                })
            });
        }
        match &mut self.0 {
            Some(known) => known.look(whole),
            None => Ok(None),
        }
    }
}

/// Without control characters, and no longer than a name is.
fn tidy(text: &str) -> String {
    text.trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use super::*;

    struct Fake {
        lists: Arc<AtomicUsize>,
        glances: Vec<&'static str>,
        asks: usize,
    }

    impl Source for Fake {
        fn glance(&mut self) -> Result<String, String> {
            self.glances.pop().map(Into::into).ok_or("gone".into())
        }

        fn list(&mut self) -> Result<Vec<Guest>, String> {
            self.lists.fetch_add(1, Ordering::Relaxed);
            Ok(vec![Guest::default()])
        }

        fn ask_some(&mut self, list: &mut [Guest]) -> bool {
            if self.asks == 0 {
                return false;
            }
            self.asks -= 1;
            list[0].os = "Debian".into();
            true
        }
    }

    #[test]
    fn the_list_is_made_only_when_something_changed() {
        let lists = Arc::new(AtomicUsize::new(0));
        let mut known = Known {
            kind: Hypervisor::Proxmox,
            source: Box::new(Fake {
                lists: Arc::clone(&lists),
                glances: vec!["b", "b", "b", "a", "a"],
                asks: 1,
            }),
            glanced: None,
            list: Vec::new(),
        };
        let made = || lists.load(Ordering::Relaxed);
        assert_eq!(known.look(false).unwrap().unwrap()[0].os, "Debian");
        assert_eq!((known.look(false).unwrap(), made()), (None, 1));
        assert!(known.look(false).unwrap().is_some());
        assert_eq!((known.look(false).unwrap(), made()), (None, 2));
        assert!(known.look(true).unwrap().is_some());
        assert_eq!(made(), 3);
        assert_eq!(known.look(false), Err("gone".into()));
    }

    #[test]
    fn this_device_answers_or_is_no_hypervisor() {
        let is_one = facts::hypervisor().is_some();
        let mut guests = Guests::default();
        assert_eq!(guests.look(true).unwrap().is_some(), is_one);
    }
}
