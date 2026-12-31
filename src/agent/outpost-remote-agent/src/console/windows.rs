// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The real stage and kit on Windows: helpers in one of its sessions, with
//! this process's own rights, so that they see the sign-in screen and requests
//! for permission as well.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    thread,
    time::Duration,
};

use capture::{Bitmap, Device, Display, Error, Source, panel::Card};
use input::{
    Input,
    below::Below,
    clipboard::{Clipboard, Hear},
    sign_in::{self, Prompts},
};
use service::{
    contained::{Program, start_in_session},
    restart::{self, SafeMode},
};
use video::{Encoder, Settings};
use wire::{
    RemoteDesktop,
    remote::{Ability, Can, LogonSession},
    remote_desktop::State,
};

use crate::{
    abilities::sentence,
    consent::Person,
    kit::{Board, Closed, Kit, Lost, Pressed, Showing, listed},
    printing::{Printed, Printer},
    stage::{Helper, Stage},
};

#[derive(Default)]
pub struct Console {
    /// Where the logon session that has the device's screen is noted, so that
    /// it is left even if this process ends before it can.
    note: OnceLock<PathBuf>,
    /// Whether a printer was added since this process started, held while one
    /// is added or taken away.
    printed: Arc<Mutex<bool>>,
    /// What a helper can do here.
    abilities: OnceLock<Vec<Ability>>,
}

/// Where the printer's files are.
fn printing_in(state: &Path) -> PathBuf {
    state.join("printing")
}

/// The spooler may start later than the agent does, or not at all.
const SPOOLER_EVERY: Duration = Duration::from_secs(5);
const SPOOLER_TRIES: u32 = 60;

impl Printer for service::printer::Printer {
    fn look(&mut self) -> io::Result<Option<Printed>> {
        let Some(job) = self.look()? else {
            return Ok(None);
        };
        let pdf = fs::read(&job.file);
        if let Err(error) = fs::remove_file(&job.file) {
            tracing::warn!(%error, "what was printed is still there");
        }
        match pdf {
            Ok(pdf) => Ok(Some(Printed {
                name: job.name,
                pages: job.pages,
                pdf,
            })),
            // The printer is well, and the next one may be, too.
            Err(error) => {
                tracing::warn!(%error, "what was printed cannot be read");
                Ok(None)
            }
        }
    }
}

impl Console {
    fn note(&self, session: Option<u32>) {
        let Some(note) = self.note.get() else { return };
        let done = match session {
            // Another start of Windows has other sessions of the same number.
            Some(id) => fs::write(note, format!("{id} {}", service::os::started_at())),
            None => match fs::remove_file(note) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                done => done,
            },
        };
        if let Err(error) = done {
            tracing::warn!(%error, "it is not noted which logon session is shown");
        }
    }

    /// The session that is still shown from before, by the note.
    fn left_over(note: &str, started_at: u64) -> Option<u32> {
        let (id, then) = note.split_once(' ')?;
        // The clock is set now and then.
        let same = then.parse::<u64>().ok()?.abs_diff(started_at) < 30;
        same.then(|| id.parse().ok())?
    }
}

impl Stage for Console {
    fn console(&self) -> Option<u32> {
        service::os::console_session()
    }

    fn sessions(&self) -> Vec<LogonSession> {
        let all = service::os::sessions().unwrap_or_default();
        // Whoever is at the device's screen would lose it to another.
        let taken = all.iter().find(|s| s.console && s.active);
        let taken = taken.and_then(|s| s.user.clone());
        let described = |s: &service::os::Session| LogonSession {
            id: s.id,
            user: s.user.clone().unwrap_or_default(),
            console: s.console,
            active: s.active,
            unavailable: match &taken {
                Some(user) if !s.active && !s.console => {
                    format!("It would take the device's screen from {user}, who is using it.")
                }
                _ => String::new(),
            },
        };
        all.iter().map(described).collect()
    }

    fn person(&self, session: u32) -> Person {
        let all = service::os::sessions().unwrap_or_default();
        let user = all.into_iter().find(|s| s.id == session);
        Person {
            name: user.and_then(|s| s.user).unwrap_or_default(),
            is_locked: service::os::is_locked(session),
        }
    }

    /// Windows draws nothing for a session that nobody sees: it is given the
    /// device's own screen for as long as it is shown.
    fn enter(&self, session: u32) -> Result<(), String> {
        self.note(Some(session));
        service::os::to_console(session).map_err(|e| {
            self.note(None);
            e.to_string()
        })
    }

    fn leave(&self, session: u32) {
        if let Err(error) = service::os::disconnect(session) {
            tracing::warn!(%error, session, "a logon session stays connected");
        }
        self.note(None);
    }

    fn start(&self, session: u32, sent: u64, dropped: u64) -> io::Result<Helper> {
        let program = std::env::current_exe()?;
        let (theirs, to) = io::pipe()?;
        let (from, output) = io::pipe()?;
        let helper = start_in_session(
            &Program {
                directory: program.parent().map(Into::into).unwrap_or_default(),
                program,
                arguments: vec!["helper".into(), sent.to_string(), dropped.to_string()],
                ..Program::default()
            },
            session,
            theirs,
            output,
        )?;
        Ok(Helper {
            to: Box::new(to),
            from: Box::new(from),
            guard: Box::new(helper),
        })
    }

    fn desktop(&self) -> RemoteDesktop {
        // The same in every logon session, and for as long as this runs.
        let abilities = self.abilities.get_or_init(|| listed(&Screen::new()));
        RemoteDesktop {
            state: State::Ready.into(),
            abilities: abilities.clone(),
            ..RemoteDesktop::default()
        }
    }

    fn secure_attention(&self) -> Result<(), String> {
        service::attention::send()
    }

    fn start_folder(&self) -> Option<PathBuf> {
        let desktop = service::os::console_session().and_then(service::os::desktop_of);
        desktop.or_else(|| Some(service::os::system_drive()))
    }

    fn drives(&self) -> Vec<String> {
        service::os::drives()
    }

    fn seal(&self, what: &[u8], bound_to: &str) -> io::Result<Vec<u8>> {
        service::protect::seal(what, bound_to.as_bytes())
    }

    fn unseal(&self, sealed: &[u8], bound_to: &str) -> io::Result<Vec<u8>> {
        service::protect::open(sealed, bound_to.as_bytes())
    }

    fn can(&self, what: Can) -> Result<(), String> {
        match what {
            Can::LockScreen => Err("Ctrl+Alt+Del does it on this device.".into()),
            Can::SafeMode => restart::may_use_safe_mode().map_err(|e| sentence(&e)),
            Can::Print => service::printer::can_print(),
            _ => Ok(()),
        }
    }

    fn printer(&self, state: &Path) -> Result<Box<dyn Printer>, String> {
        let mut printed = self.printed.lock().unwrap_or_else(|p| p.into_inner());
        *printed = true;
        let printer = service::printer::Printer::add(&printing_in(state));
        Ok(Box::new(printer.map_err(|e| e.to_string())?))
    }

    fn begin(&self, state: &Path) {
        let (folder, printed) = (printing_in(state), self.printed.clone());
        thread::spawn(move || {
            for _ in 0..SPOOLER_TRIES {
                {
                    let printed = printed.lock().unwrap_or_else(|p| p.into_inner());
                    // Adding one takes away the one before.
                    if *printed || service::printer::remove(&folder).is_ok() {
                        return;
                    }
                }
                thread::sleep(SPOOLER_EVERY);
            }
            tracing::error!("a printer may be left from before");
        });
        match SafeMode::new(state).clear() {
            Ok(false) => {}
            Ok(true) => tracing::info!("the next start is a normal one again"),
            Err(error) => tracing::error!(%error, "Windows stays in safe mode"),
        }
        let note = self.note.get_or_init(|| state.join("shown-session"));
        let noted = fs::read_to_string(note).unwrap_or_default();
        if let Some(session) = Self::left_over(&noted, service::os::started_at()) {
            tracing::info!(session, "a logon session is left that was still shown");
            self.leave(session);
        }
        self.note(None);
    }

    fn restart(&self, safe_mode: bool, state: &Path) -> Result<(), String> {
        let setting = SafeMode::new(state);
        if safe_mode {
            restart::may_use_safe_mode()?;
            setting.set(&service::SERVICES).map_err(|e| e.to_string())?;
        }
        restart::restart().map_err(|e| {
            if let Err(error) = setting.clear() {
                tracing::error!(%error, "the next start is still one in safe mode");
            }
            e.to_string()
        })
    }
}

impl Board for capture::Board {
    fn show(&self, picture: Arc<Bitmap>) {
        self.show(picture);
    }
}

/// This session's screen, encoders and input.
pub struct Screen;

impl Screen {
    pub fn new() -> Self {
        capture::prepare();
        Self
    }
}

impl Default for Screen {
    fn default() -> Self {
        Self::new()
    }
}

/// This session's.
pub fn kit() -> Arc<dyn Kit> {
    Arc::new(Screen::new())
}

impl Kit for Screen {
    fn displays(&self) -> Result<Vec<Display>, Error> {
        capture::displays()
    }

    fn open(&self, display: u32) -> Result<Box<dyn Source>, Error> {
        capture::open(display)
    }

    fn encoder(
        &self,
        settings: Settings,
        device: Option<&Device>,
        software: bool,
        failed: &[String],
    ) -> Result<Box<dyn Encoder>, video::Error> {
        video::encoder(settings, device, software, failed)
    }

    fn can(&self, what: Can) -> Result<(), String> {
        match what {
            Can::H264 if video::encoders().is_empty() => {
                Err("This device has no encoder of H.264.".into())
            }
            Can::BlankScreens if !capture::can_cover() => {
                Err("Needs Windows 10 version 2004 or later on the device.".into())
            }
            Can::Sound => sound::can_listen().map_err(|e| e.0),
            _ => Ok(()),
        }
    }

    fn input(&self) -> Box<dyn Input + Send> {
        input::open()
    }

    fn cover(&self, lost: Lost) -> Result<Box<dyn Send>, String> {
        let cover = capture::Cover::new(lost).map_err(|e| e.to_string())?;
        Ok(Box::new(cover))
    }

    fn stay_awake(&self) -> Result<Box<dyn Send>, String> {
        let awake = service::awake::Awake::new().map_err(|e| e.to_string())?;
        Ok(Box::new(awake))
    }

    fn clipboard(&self, hear: Hear) -> Result<Box<dyn Clipboard>, String> {
        input::clipboard::open(hear).map_err(|e| e.0)
    }

    fn listen(&self) -> Result<Box<dyn sound::Source>, String> {
        sound::listen().map_err(|e| e.0)
    }

    fn board(&self, title: &str, closed: Closed) -> Result<Box<dyn Board>, String> {
        let board = capture::Board::open(title, closed).map_err(|e| e.to_string())?;
        Ok(Box::new(board))
    }

    fn panel(&self, card: Card, pressed: Pressed) -> Result<Box<dyn Showing>, String> {
        super::panel(card, pressed)
    }

    fn meets(&self) -> bool {
        true
    }

    fn prompts(&self) -> Box<dyn Prompts> {
        sign_in::open()
    }

    fn below(&self, x: i32, y: i32) -> Below {
        input::below::below(x, y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_session_of_this_start_is_left() {
        assert_eq!(Console::left_over("3 1000", 1002), Some(3));
        assert_eq!(Console::left_over("3 1000", 2000), None);
        assert_eq!(Console::left_over("", 0), None);
        assert_eq!(Console::left_over("x 0", 0), None);
    }
}
