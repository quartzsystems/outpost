// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The real stage and kit on a Mac.
//!
//! Only launchd starts something in a desktop that may see it. So one of ours
//! waits in each, the login window's included ([`waiting`]). It says over a
//! socket what can be done there, and starts a helper when the service wants
//! one. That is a new process each time: what somebody has allowed in System
//! Settings only counts for those that begin after it.

mod door;
mod screen;
mod waiting;

use std::{
    io,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{Arc, Mutex, PoisonError},
    thread,
};

use service::desktops;
use wire::{
    RemoteDesktop,
    remote::{Can, LogonSession},
    remote_desktop::{Permission, State},
};

use self::door::Door;
pub use self::screen::{Screen, kit};
use crate::{
    consent::Person,
    device_key::DeviceKey,
    printing::Printer,
    stage::{Helper, Stage},
};

/// The oldest macOS whose screen is shown.
const OLDEST: u32 = 13;

const TOO_OLD: &str = "Needs macOS 13 or later on the device";
const NOT_STARTED: &str = "Outpost has not started in the Mac's desktop yet";
const BEHIND: &str = "macOS shows only the desktop that is on the Mac's own screen.";
const NO_ACCESSIBILITY: &str = "Needs Accessibility, which nobody has allowed on the Mac yet.";
const FILE_VAULT: &str = "This Mac has FileVault: after the restart somebody has to unlock it at \
                          its own keyboard before it is back.";

/// `outpost-remote-agent helper wait`, `… helper abilities` or
/// `… helper SENT DROPPED TICKET`: all three within a desktop.
pub fn helper(arguments: &[String]) -> ExitCode {
    match arguments {
        [what] if what == "wait" => capture::run_app(waiting::wait),
        [what] if what == "abilities" => waiting::say(),
        [sent, dropped, ticket] => {
            let numbers = (sent.parse(), dropped.parse(), ticket.parse());
            let (Ok(sent), Ok(dropped), Ok(ticket)) = numbers else {
                return ExitCode::FAILURE;
            };
            capture::run_app(move || match door::come(ticket) {
                Ok((from, to)) => {
                    crate::helper::run(kit(), from, to, sent, dropped);
                    0
                }
                Err(error) => {
                    eprintln!("the service does not let this helper in: {error}");
                    1
                }
            })
        }
        _ => ExitCode::FAILURE,
    }
}

#[derive(Default)]
pub struct Console {
    door: Arc<Door>,
    key: Mutex<Option<DeviceKey>>,
}

impl Console {
    fn with_key<T>(&self, act: impl FnOnce(&DeviceKey) -> io::Result<T>) -> io::Result<T> {
        let key = self.key.lock().unwrap_or_else(PoisonError::into_inner);
        act(key.as_ref().ok_or(io::ErrorKind::NotFound)?)
    }
}

fn not_possible(reason: &str) -> RemoteDesktop {
    RemoteDesktop {
        state: State::NotPossible.into(),
        reason: reason.into(),
        ..RemoteDesktop::default()
    }
}

/// Which of the desktops the screen shows, by the account it is of.
fn shown(of: &[(u32, u32)], at_console: Option<u32>) -> Option<u32> {
    // The newest, if there are more: every login window is root's.
    let mut theirs = of.iter().rev().filter(|(_, uid)| Some(*uid) == at_console);
    theirs.next().map(|(id, _)| *id)
}

impl Stage for Console {
    fn console(&self) -> Option<u32> {
        shown(&self.door.desktops(), desktops::at_console().ok())
    }

    fn sessions(&self) -> Vec<LogonSession> {
        let all = self.door.desktops();
        let front = shown(&all, desktops::at_console().ok());
        let described = |&(id, uid): &(u32, u32)| {
            let console = Some(id) == front;
            // A login window behind a desktop is nobody's.
            (console || uid != 0).then(|| LogonSession {
                id,
                user: match uid {
                    0 => String::new(),
                    _ => desktops::account(uid).map(|a| a.name).unwrap_or_default(),
                },
                console,
                active: console,
                unavailable: if console {
                    String::new()
                } else {
                    BEHIND.into()
                },
            })
        };
        all.iter().filter_map(described).collect()
    }

    fn person(&self, session: u32) -> Person {
        let there = self.sessions().into_iter().find(|s| s.id == session);
        let name = there.map(|s| s.user).unwrap_or_default();
        Person {
            is_locked: !name.is_empty() && desktops::is_locked(),
            name,
        }
    }

    fn enter(&self, _session: u32) -> Result<(), String> {
        Err("macOS shows only the one that is on the Mac's own screen".into())
    }

    fn leave(&self, _session: u32) {}

    fn start(&self, session: u32, sent: u64, dropped: u64) -> io::Result<Helper> {
        self.door.start(session, sent, dropped)
    }

    fn desktop(&self) -> RemoteDesktop {
        if desktops::version() < OLDEST {
            return not_possible(TOO_OLD);
        }
        let said = self.console().and_then(|id| self.door.said(id));
        said.unwrap_or_else(|| not_possible(NOT_STARTED))
    }

    fn secure_attention(&self) -> Result<(), String> {
        Err("a Mac has none".into())
    }

    fn lock_is_keys(&self) -> bool {
        true
    }

    fn start_folder(&self) -> Option<PathBuf> {
        let uid = desktops::at_console().ok().filter(|uid| *uid != 0);
        let home = uid.and_then(desktops::account).map(|a| a.home);
        let desktop = home.map(|h| h.join("Desktop")).filter(|d| d.is_dir());
        desktop.or_else(|| Some("/".into()))
    }

    fn drives(&self) -> Vec<String> {
        desktops::volumes()
    }

    fn seal(&self, what: &[u8], bound_to: &str) -> io::Result<Vec<u8>> {
        self.with_key(|key| key.seal(what, bound_to.as_bytes()))
    }

    fn unseal(&self, sealed: &[u8], bound_to: &str) -> io::Result<Vec<u8>> {
        self.with_key(|key| key.open(sealed, bound_to.as_bytes()))
    }

    fn can(&self, what: Can) -> Result<(), String> {
        match what {
            Can::SecureAttention => {
                Err("A Mac has no Ctrl+Alt+Del. Lock Screen does what it is for.".into())
            }
            Can::LockScreen => {
                let said = self.console().and_then(|id| self.door.said(id));
                let missing = said.map(|s| s.missing).unwrap_or_default();
                if missing.contains(&Permission::Accessibility.into()) {
                    return Err(NO_ACCESSIBILITY.into());
                }
                Ok(())
            }
            Can::SafeMode => Err("Only Windows has a safe mode.".into()),
            Can::Print => Err("Printing from Macs is not available yet.".into()),
            Can::StoreCredentials => self
                .with_key(|_| Ok(()))
                .map_err(|_| "The Mac's keychain does not keep anything for Outpost.".into()),
            _ => Ok(()),
        }
    }

    fn printer(&self, _state: &Path) -> Result<Box<dyn Printer>, String> {
        Err("this system has none".into())
    }

    fn begin(&self, _state: &Path) {
        if desktops::version() < OLDEST {
            return;
        }
        match DeviceKey::of_system() {
            Ok(key) => *self.key.lock().unwrap_or_else(PoisonError::into_inner) = Some(key),
            Err(error) => tracing::error!(%error, "no credentials can be stored"),
        }
        if let Err(error) = self.door.open(Path::new(desktops::SOCKET)) {
            tracing::error!(%error, "nothing in the desktops can reach this service");
            return;
        }
        // An agent that updated itself has not been installed with it.
        thread::spawn(|| {
            if let Err(error) = desktops::install() {
                tracing::error!(%error, "nothing starts in the desktops that shows them");
            }
        });
    }

    fn before_restart(&self) -> Option<String> {
        desktops::waits_when_it_starts().then(|| FILE_VAULT.into())
    }

    fn restart(&self, safe_mode: bool, _state: &Path) -> Result<(), String> {
        if safe_mode {
            return Err("only Windows has a safe mode".into());
        }
        desktops::restart().map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_of_who_is_there_is_shown() {
        // Two login windows, and two people.
        let all = [(1, 0), (2, 501), (3, 502), (4, 0)];
        assert_eq!(shown(&all, Some(501)), Some(2));
        assert_eq!(shown(&all, Some(0)), Some(4));
        assert_eq!(shown(&all, Some(503)), None);
        assert_eq!(shown(&all, None), None);
    }
}
