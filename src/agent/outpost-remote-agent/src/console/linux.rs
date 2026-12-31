// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The real stage and kit on Linux: helpers in the desktop of one of its logon
//! sessions, as whoever that is of. The login screen is the desktop of an
//! account of its own.

use std::{
    io::{self, Read as _},
    path::{Path, PathBuf},
    process::{Child, Stdio},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use capture::{Bitmap, Device, Display, Error, Source, panel::Card};
use input::{
    Input,
    below::Below,
    clipboard::{Clipboard, Hear},
    sign_in::{self, Prompts},
};
use service::logins::{self, Kind, Login};
use video::{Encoder, Settings};
use wire::{
    Message as _, RemoteDesktop,
    remote::{Abilities, Ability, Can, LogonSession},
    remote_desktop::State,
};

use super::{program, tokens::Tokens, wayland};
use crate::{
    consent::Person,
    device_key::DeviceKey,
    helper::ASKS,
    kit::{Board, Closed, Kit, Lost, Pressed, Showing},
    printing::Printer,
    stage::{Helper, Stage},
};

/// A desktop that was asked in vain what it can do is asked again after this
/// long: its programs may only just be starting.
const ASK_AGAIN: Duration = Duration::from_secs(20);

const TEXT_CONSOLE: &str = "The device shows a text console now, and not its desktop";
const LOCKED: &str =
    "The device is locked, and its desktop shows nothing until somebody unlocks it there";
const NOT_SHOWN: &str = "The device's screen shows another session now.";

/// What is known of a desktop: which session's, and what a helper said there.
struct Asked {
    session: u32,
    at: Instant,
    said: Said,
}

/// What a helper could do, and whether somebody there is asked first; or why it
/// can show nothing.
type Said = Result<(Vec<Ability>, bool), String>;

#[derive(Default)]
pub struct Console {
    asked: Mutex<Option<Asked>>,
    key: Mutex<Option<DeviceKey>>,
    tokens: Mutex<Option<Tokens>>,
}

/// Ends the helper, if it is still there.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The session on the device's own screens.
fn at_console(all: &[Login]) -> Option<&Login> {
    all.iter()
        .find(|l| l.at_seat && l.active && l.kind != Kind::Text)
}

fn is_gnome(login: &Login) -> bool {
    let desktop = login.desktop().ok();
    let name = desktop.and_then(|d| d.get("XDG_CURRENT_DESKTOP").cloned());
    name.is_some_and(|name| name.to_string_lossy().contains("GNOME"))
}

fn find(session: u32) -> io::Result<Login> {
    let all = logins::all()?;
    let found = all.into_iter().find(|l| l.id == session);
    found.ok_or_else(|| io::ErrorKind::NotFound.into())
}

/// Starts a helper in a session's desktop, with what somebody there wanted
/// remembered.
fn helper(login: &Login, arguments: &[String], token: &str) -> io::Result<Child> {
    login
        .desktop()?
        .command(program::helper()?)
        .env(wayland::TOKEN, token)
        // Else each of its threads, of which every stream has new ones, may
        // keep memory of its own that no other uses.
        .env("MALLOC_ARENA_MAX", "2")
        .arg("helper")
        .args(arguments)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
}

/// What can be done in a session, by a helper that only says so.
fn ask(login: &Login, token: &str) -> Said {
    let asked = || -> io::Result<(Vec<Ability>, bool)> {
        let mut child = Running(helper(login, &["abilities".into()], token)?);
        let mut said = Vec::new();
        if let Some(mut from) = child.0.stdout.take() {
            from.read_to_end(&mut said)?;
        }
        let done = child.0.wait()?;
        let asks = done.code() == Some(ASKS.into());
        if !done.success() && !asks {
            let why = String::from_utf8(said).ok().filter(|why| !why.is_empty());
            let why = why.unwrap_or_else(|| "its desktop does not let us in".into());
            return Err(io::Error::other(why));
        }
        let abilities = Abilities::decode(&said[..]).map_err(io::Error::other)?;
        Ok((abilities.list, asks))
    };
    asked().map_err(|e| e.to_string())
}

impl Console {
    fn token(&self, login: &Login) -> String {
        let tokens = self.tokens.lock().unwrap_or_else(PoisonError::into_inner);
        let token = tokens.as_ref().and_then(|t| t.of(login.uid));
        token.unwrap_or_default()
    }

    fn abilities(&self, login: &Login) -> Said {
        let mut asked = self.asked.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(asked) = &*asked
            && asked.session == login.id
            && (asked.said.is_ok() || asked.at.elapsed() < ASK_AGAIN)
        {
            return asked.said.clone();
        }
        let said = ask(login, &self.token(login));
        if let Err(why) = &said {
            tracing::warn!(why, session = login.name, "the desktop cannot be shown yet");
        }
        *asked = Some(Asked {
            session: login.id,
            at: Instant::now(),
            said: said.clone(),
        });
        said
    }

    fn with_key<T>(&self, act: impl FnOnce(&DeviceKey) -> io::Result<T>) -> io::Result<T> {
        let key = self.key.lock().unwrap_or_else(PoisonError::into_inner);
        act(key.as_ref().ok_or(io::ErrorKind::NotFound)?)
    }
}

fn not_possible(reason: impl Into<String>) -> RemoteDesktop {
    RemoteDesktop {
        state: State::NotPossible.into(),
        reason: reason.into(),
        ..RemoteDesktop::default()
    }
}

impl Stage for Console {
    fn console(&self) -> Option<u32> {
        at_console(&logins::all().ok()?).map(|l| l.id)
    }

    fn sessions(&self) -> Vec<LogonSession> {
        let all = logins::all().unwrap_or_default();
        let shown = at_console(&all).map(|l| l.id);
        let described = |l: &Login| {
            let console = Some(l.id) == shown;
            LogonSession {
                id: l.id,
                user: if l.is_greeter {
                    String::new()
                } else {
                    l.user.clone()
                },
                console,
                // One of the device's own that is behind another is not drawn.
                active: console || !l.at_seat,
                unavailable: if console || !l.at_seat {
                    String::new()
                } else {
                    NOT_SHOWN.into()
                },
            }
        };
        let desktops = all
            .iter()
            .filter(|l| l.kind == Kind::X11 || Some(l.id) == shown);
        desktops.map(described).collect()
    }

    fn person(&self, session: u32) -> Person {
        // Nobody is at the login screen, whose account that is.
        let login = find(session).ok().filter(|l| !l.is_greeter);
        login.map_or_else(Person::default, |l| Person {
            is_locked: l.locked,
            name: l.user,
        })
    }

    fn enter(&self, _session: u32) -> Result<(), String> {
        Err("the device's screen shows another one".into())
    }

    fn leave(&self, _session: u32) {}

    fn start(&self, session: u32, sent: u64, dropped: u64) -> io::Result<Helper> {
        let arguments = [sent.to_string(), dropped.to_string()];
        let login = find(session)?;
        let mut child = helper(&login, &arguments, &self.token(&login))?;
        let missing = || io::Error::other("no pipe to the helper");
        let (to, from) = (child.stdin.take(), child.stdout.take());
        let guard = Running(child);
        Ok(Helper {
            to: Box::new(to.ok_or_else(missing)?),
            from: Box::new(from.ok_or_else(missing)?),
            guard: Box::new(guard),
        })
    }

    fn desktop(&self) -> RemoteDesktop {
        let no_desktop = || RemoteDesktop {
            state: State::NoDesktop.into(),
            ..RemoteDesktop::default()
        };
        let Ok(all) = logins::all() else {
            return no_desktop();
        };
        let Some(login) = at_console(&all) else {
            return if logins::has_desktop() {
                not_possible(TEXT_CONSOLE)
            } else {
                no_desktop()
            };
        };
        if login.kind == Kind::Wayland {
            if login.is_greeter {
                return not_possible("The login screen of this device cannot be shown");
            }
            // The only one that shows nothing then, see the kit.
            if login.locked && is_gnome(login) {
                return not_possible(LOCKED);
            }
        }
        match self.abilities(login) {
            Ok((abilities, asks)) => RemoteDesktop {
                state: if asks {
                    State::NeedsConsent.into()
                } else {
                    State::Ready.into()
                },
                abilities,
                ..RemoteDesktop::default()
            },
            Err(why) => not_possible(format!("The desktop cannot be shown: {why}")),
        }
    }

    /// The system knows no such thing: desktops have it as a shortcut.
    fn secure_attention(&self) -> Result<(), String> {
        Err("this system has none".into())
    }

    fn attention_is_keys(&self) -> bool {
        true
    }

    fn start_folder(&self) -> Option<PathBuf> {
        let all = logins::all().unwrap_or_default();
        let login = at_console(&all).filter(|l| !l.is_greeter);
        let desktop = login.and_then(|l| l.desktop().ok()?.folder());
        desktop.or_else(|| Some("/".into()))
    }

    fn drives(&self) -> Vec<String> {
        logins::drives()
    }

    fn seal(&self, what: &[u8], bound_to: &str) -> io::Result<Vec<u8>> {
        self.with_key(|key| key.seal(what, bound_to.as_bytes()))
    }

    fn unseal(&self, sealed: &[u8], bound_to: &str) -> io::Result<Vec<u8>> {
        self.with_key(|key| key.open(sealed, bound_to.as_bytes()))
    }

    fn can(&self, what: Can) -> Result<(), String> {
        match what {
            Can::LockScreen => {
                Err("Desktops of Linux have keys of their own for it, mostly Super+L.".into())
            }
            Can::SafeMode => Err("Only Windows has a safe mode.".into()),
            Can::Print => Err("Printing from Linux devices is not available yet.".into()),
            Can::StoreCredentials => self
                .with_key(|_| Ok(()))
                .map_err(|_| "This device has no key to keep them with.".into()),
            _ => Ok(()),
        }
    }

    fn printer(&self, _state: &Path) -> Result<Box<dyn Printer>, String> {
        Err("this system has none".into())
    }

    fn remember(&self, session: u32, token: &str) {
        let Ok(login) = find(session) else { return };
        {
            let tokens = self.tokens.lock().unwrap_or_else(PoisonError::into_inner);
            let kept = tokens.as_ref().map(|t| t.keep(login.uid, token));
            if let Some(Err(error)) = kept {
                tracing::error!(%error, "what was allowed is not remembered");
            }
        }
        // Whether somebody is asked is another matter now.
        *self.asked.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    fn begin(&self, state: &Path) {
        *self.tokens.lock().unwrap_or_else(PoisonError::into_inner) = Some(Tokens::of_state(state));
        match DeviceKey::of(state) {
            Ok(key) => {
                *self.key.lock().unwrap_or_else(PoisonError::into_inner) = Some(key);
            }
            Err(error) => tracing::error!(%error, "no credentials can be stored"),
        }
    }

    fn restart(&self, safe_mode: bool, _state: &Path) -> Result<(), String> {
        if safe_mode {
            return Err("only Windows has a safe mode".into());
        }
        logins::restart().map_err(|e| e.to_string())
    }
}

impl Board for capture::Board {
    fn show(&self, picture: Arc<Bitmap>) {
        self.show(picture);
    }
}

/// This session's screen, encoders and input.
#[derive(Default)]
pub struct Screen;

impl Screen {
    pub fn new() -> Self {
        Self
    }
}

/// That of the desktop this program was started in.
pub fn kit() -> Arc<dyn Kit> {
    let is_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty());
    if is_wayland {
        Arc::new(wayland::Screen::new())
    } else {
        Arc::new(Screen::new())
    }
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
            Can::BlankScreens => Err(
                "An X server would leave the screens dark if the session ended unexpectedly."
                    .into(),
            ),
            Can::BlockInput => input::can_block().map_err(|e| e.0),
            Can::Sound => sound::can_listen().map_err(|e| e.0),
            _ => Ok(()),
        }
    }

    fn input(&self) -> Box<dyn Input + Send> {
        input::open()
    }

    fn cover(&self, _lost: Lost) -> Result<Box<dyn Send>, String> {
        Err("this system cannot do that".into())
    }

    fn stay_awake(&self) -> Result<Box<dyn Send>, String> {
        // The server's own timers, and those of whoever else sends it to sleep.
        let lit = capture::Lit::new();
        let awake = portal::Awake::new();
        match (&lit, &awake) {
            (Err(e), Err(_)) => Err(e.to_string()),
            _ => Ok(Box::new((lit.ok(), awake.ok()))),
        }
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
