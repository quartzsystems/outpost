// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Where helpers run.

use std::{
    collections::VecDeque,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, Weak},
    thread,
};

use wire::{
    RemoteDesktop,
    remote::{Can, LogonSession},
    remote_desktop::State,
};

use crate::{
    consent::Person,
    helper,
    kit::{Kit, listed},
    printing::{Printed, Printer},
};

/// A running helper. It ends when `to` is dropped, and at the latest with the
/// `guard`.
pub struct Helper {
    pub to: Box<dyn Write + Send>,
    pub from: Box<dyn Read + Send>,
    pub guard: Box<dyn Send>,
}

/// What of a session the service does or knows of, see [`Stage::can`].
pub const SERVICES: [Can; 9] = [
    Can::SecureAttention,
    Can::LockScreen,
    Can::Restart,
    Can::SafeMode,
    Can::StoreCredentials,
    Can::Print,
    Can::LogonSessions,
    Can::Files,
    Can::AskPermission,
];

pub trait Stage: Send + Sync {
    /// The session at the console. `None` while nobody has it, between two
    /// users.
    fn console(&self) -> Option<u32>;
    /// That one, and all that people are signed in to.
    fn sessions(&self) -> Vec<LogonSession>;
    /// Who is signed in to one, and whether their screen is locked. It may take
    /// a while.
    fn person(&self, session: u32) -> Person;
    /// Makes one that nobody sees such that it can be shown. An error is for
    /// the person at the viewer.
    fn enter(&self, session: u32) -> Result<(), String>;
    /// Leaves it again as it was found.
    fn leave(&self, session: u32);
    /// Starts a helper in a session. Its frames are numbered on from `sent`,
    /// of which `dropped` were given up.
    fn start(&self, session: u32, sent: u64, dropped: u64) -> io::Result<Helper>;
    /// Somebody in this session wants this remembered, so that they are not asked
    /// again whether their screen may be shown; empty: nothing.
    fn remember(&self, _session: u32, _token: &str) {}
    /// Whether the screen can be shown now, and what a helper could do. Asked
    /// often, on a thread that may wait.
    fn desktop(&self) -> RemoteDesktop;
    /// Ctrl+Alt+Del. An error is for the person at the viewer.
    fn secure_attention(&self) -> Result<(), String>;
    /// It is only keys here, which a helper presses like others.
    fn attention_is_keys(&self) -> bool {
        false
    }
    /// The screen is locked by keys here, which a helper presses.
    fn lock_is_keys(&self) -> bool {
        false
    }
    /// Locks the screen of whoever is signed in at the console.
    fn lock_screen(&self) -> Result<(), String> {
        Err("this device has nothing for it".into())
    }
    /// Where somebody who looks for a file begins: at the desktop of whoever is
    /// signed in at the console.
    fn start_folder(&self) -> Option<PathBuf>;
    /// The drives there are, as paths.
    fn drives(&self) -> Vec<String>;
    /// Seals something such that only this device can open it, for the same
    /// one it is bound to.
    fn seal(&self, what: &[u8], bound_to: &str) -> io::Result<Vec<u8>>;
    fn unseal(&self, sealed: &[u8], bound_to: &str) -> io::Result<Vec<u8>>;
    /// Whether this can be done here; if not, why, for people. Asked for all of
    /// [`SERVICES`]. It may take a while.
    fn can(&self, what: Can) -> Result<(), String>;
    /// Adds the printer, with its files in the directory `state`.
    fn printer(&self, state: &Path) -> Result<Box<dyn Printer>, String>;
    /// The agent has started: takes back what must not outlive a restart, or
    /// an agent that ended without doing so. What there is to know about that
    /// is in the directory `state`.
    fn begin(&self, state: &Path);
    /// What somebody should know, as a sentence, who is about to restart the
    /// device. It may take a while.
    fn before_restart(&self) -> Option<String> {
        None
    }
    /// Has the device restart in a moment. An error is for the person at the
    /// viewer.
    fn restart(&self, safe_mode: bool, state: &Path) -> Result<(), String>;
}

/// A session of a device that has none, and its screen.
#[derive(Clone)]
pub struct PretendSession {
    pub about: LogonSession,
    pub is_locked: bool,
    pub kit: Arc<dyn Kit>,
}

/// Helpers as threads of this process, for tests. The sessions are changed at
/// will.
#[derive(Clone)]
pub struct InProcess(
    Arc<Mutex<Vec<PretendSession>>>,
    Arc<Mutex<Restarts>>,
    Arc<Mutex<Weak<Pipe>>>,
    /// The folder that is its only drive.
    Arc<Mutex<Option<PathBuf>>>,
    Arc<Mutex<Paper>>,
);

/// The printer of a device that is not one.
#[derive(Default)]
pub struct Paper {
    pub is_there: bool,
    /// Why there can be none.
    pub cannot: Option<String>,
    /// What was printed and nobody has taken yet.
    pub printed: VecDeque<Printed>,
}

struct Pretended(Arc<Mutex<Paper>>);

fn paper(paper: &Mutex<Paper>) -> MutexGuard<'_, Paper> {
    paper.lock().unwrap_or_else(|p| p.into_inner())
}

impl Printer for Pretended {
    fn look(&mut self) -> io::Result<Option<Printed>> {
        let mut paper = paper(&self.0);
        if !paper.is_there {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(paper.printed.pop_front())
    }
}

impl Drop for Pretended {
    fn drop(&mut self) {
        *paper(&self.0) = Paper::default();
    }
}

/// What a helper is told through, until it is killed.
type Pipe = Mutex<Option<io::PipeWriter>>;

/// The service's end of it.
struct Told(Arc<Pipe>);

impl Write for Told {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match &mut *self.0.lock().unwrap_or_else(|p| p.into_inner()) {
            Some(pipe) => pipe.write(bytes),
            None => Err(io::ErrorKind::BrokenPipe.into()),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// What became of restarting a device that is not one.
#[derive(Default)]
pub struct Restarts {
    /// Why it would not do it.
    pub refuse: Option<String>,
    /// What to say before.
    pub before: Option<String>,
    /// Those it was asked for: in safe mode or not.
    pub asked: Vec<bool>,
}

impl InProcess {
    /// With one session, the console's.
    pub fn new(kit: Arc<dyn Kit>) -> Self {
        let about = LogonSession {
            id: 1,
            user: "anna".into(),
            console: true,
            active: true,
            unavailable: String::new(),
        };
        Self(
            Arc::new(Mutex::new(vec![PretendSession {
                about,
                is_locked: false,
                kit,
            }])),
            Arc::default(),
            Arc::default(),
            Arc::default(),
            Arc::default(),
        )
    }

    /// Its files are those in this folder.
    pub fn has_files_in(&self, folder: &Path) {
        *self.3.lock().unwrap_or_else(|p| p.into_inner()) = Some(folder.to_owned());
    }

    /// The running helper is gone, and nobody had asked it to go. A thread
    /// cannot be killed, but what it held is given back all the same.
    pub fn kill_helper(&self) {
        let told = self.2.lock().unwrap_or_else(|p| p.into_inner()).upgrade();
        if let Some(told) = told {
            told.lock().unwrap_or_else(|p| p.into_inner()).take();
        }
    }

    pub fn paper(&self) -> MutexGuard<'_, Paper> {
        paper(&self.4)
    }

    pub fn all(&self) -> MutexGuard<'_, Vec<PretendSession>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn restarts(&self) -> MutexGuard<'_, Restarts> {
        self.1.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn see(&self, session: u32, active: bool) {
        for s in self.all().iter_mut().filter(|s| s.about.id == session) {
            s.about.active = active;
        }
    }
}

impl Stage for InProcess {
    fn console(&self) -> Option<u32> {
        let all = self.all();
        all.iter().find(|s| s.about.console).map(|s| s.about.id)
    }

    fn sessions(&self) -> Vec<LogonSession> {
        self.all().iter().map(|s| s.about.clone()).collect()
    }

    fn person(&self, session: u32) -> Person {
        let all = self.all();
        let there = all.iter().find(|s| s.about.id == session);
        there.map_or_else(Person::default, |s| Person {
            name: s.about.user.clone(),
            is_locked: s.is_locked,
        })
    }

    fn enter(&self, session: u32) -> Result<(), String> {
        self.see(session, true);
        Ok(())
    }

    fn leave(&self, session: u32) {
        self.see(session, false);
    }

    fn start(&self, session: u32, sent: u64, dropped: u64) -> io::Result<Helper> {
        let (theirs, to) = io::pipe()?;
        let (from, output) = io::pipe()?;
        let all = self.all();
        let found = all.iter().find(|s| s.about.id == session);
        let kit = found.ok_or(io::ErrorKind::NotFound)?.kit.clone();
        thread::spawn(move || helper::run(kit, theirs, output, sent, dropped));
        let told = Arc::new(Mutex::new(Some(to)));
        *self.2.lock().unwrap_or_else(|p| p.into_inner()) = Arc::downgrade(&told);
        Ok(Helper {
            to: Box::new(Told(told)),
            from: Box::new(from),
            guard: Box::new(()),
        })
    }

    fn desktop(&self) -> RemoteDesktop {
        let all = self.all();
        let kit = all.iter().find(|s| s.about.console).map(|s| s.kit.clone());
        drop(all);
        match kit {
            Some(kit) => RemoteDesktop {
                state: State::Ready.into(),
                abilities: listed(&*kit),
                ..RemoteDesktop::default()
            },
            None => RemoteDesktop {
                state: State::NoDesktop.into(),
                ..RemoteDesktop::default()
            },
        }
    }

    fn secure_attention(&self) -> Result<(), String> {
        Err("there is nobody to call here".into())
    }

    fn start_folder(&self) -> Option<PathBuf> {
        self.3.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    fn drives(&self) -> Vec<String> {
        let folder = self.start_folder();
        folder.iter().map(|f| files::shown(f)).collect()
    }

    /// As a system would, though nothing here is a secret.
    fn seal(&self, what: &[u8], bound_to: &str) -> io::Result<Vec<u8>> {
        let sealed = what.iter().map(|b| b ^ 0x5a);
        Ok(bound_to.bytes().chain([0]).chain(sealed).collect())
    }

    fn unseal(&self, sealed: &[u8], bound_to: &str) -> io::Result<Vec<u8>> {
        let sealed = sealed.strip_prefix(bound_to.as_bytes());
        match sealed.and_then(|s| s.strip_prefix(&[0])) {
            Some(sealed) => Ok(sealed.iter().map(|b| b ^ 0x5a).collect()),
            None => Err(io::ErrorKind::PermissionDenied.into()),
        }
    }

    fn can(&self, what: Can) -> Result<(), String> {
        match what {
            Can::Print => self.paper().cannot.clone().map_or(Ok(()), Err),
            _ => Ok(()),
        }
    }

    fn printer(&self, _state: &Path) -> Result<Box<dyn Printer>, String> {
        self.can(Can::Print)?;
        self.paper().is_there = true;
        Ok(Box::new(Pretended(self.4.clone())))
    }

    fn begin(&self, _state: &Path) {}

    fn before_restart(&self) -> Option<String> {
        self.restarts().before.clone()
    }

    fn restart(&self, safe_mode: bool, _state: &Path) -> Result<(), String> {
        let mut restarts = self.restarts();
        if let Some(reason) = &restarts.refuse {
            return Err(reason.clone());
        }
        restarts.asked.push(safe_mode);
        Ok(())
    }
}

/// A system whose screen cannot be shown yet. The server offers no sessions
/// for it, see `release::MACOS_SESSIONS`.
#[cfg(target_os = "macos")]
pub struct NoScreen;

#[cfg(target_os = "macos")]
impl Stage for NoScreen {
    fn console(&self) -> Option<u32> {
        None
    }

    fn sessions(&self) -> Vec<LogonSession> {
        Vec::new()
    }

    fn person(&self, _session: u32) -> Person {
        Person::default()
    }

    fn enter(&self, _session: u32) -> Result<(), String> {
        Err("this system has none".into())
    }

    fn leave(&self, _session: u32) {}

    fn start(&self, _session: u32, _sent: u64, _dropped: u64) -> io::Result<Helper> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn desktop(&self) -> RemoteDesktop {
        RemoteDesktop {
            state: State::NotAvailable.into(),
            ..RemoteDesktop::default()
        }
    }

    fn secure_attention(&self) -> Result<(), String> {
        Err("this system has none".into())
    }

    fn start_folder(&self) -> Option<PathBuf> {
        None
    }

    fn drives(&self) -> Vec<String> {
        vec!["/".into()]
    }

    fn seal(&self, _what: &[u8], _bound_to: &str) -> io::Result<Vec<u8>> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn unseal(&self, _sealed: &[u8], _bound_to: &str) -> io::Result<Vec<u8>> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn can(&self, _what: Can) -> Result<(), String> {
        Err("This system has no remote desktop yet.".into())
    }

    fn printer(&self, _state: &Path) -> Result<Box<dyn Printer>, String> {
        Err("this system has none".into())
    }

    fn begin(&self, _state: &Path) {}

    fn restart(&self, _safe_mode: bool, _state: &Path) -> Result<(), String> {
        Err("this system is not restarted".into())
    }
}
