// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The kit of a Wayland desktop. It shows nothing and takes nothing unless
//! somebody at the device has allowed that, which its portal asks them. What
//! they want remembered is a token, which the service keeps.

use std::{
    env,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    thread,
    time::{Duration, Instant},
};

use capture::{Cast, Device, Display, Error, Seen, Source, panel::Card};
use input::{
    Act, Input, Through,
    below::Below,
    clipboard::{Clipboard, Hear, open_portal},
    sign_in::{self, Prompts},
};
use portal::{Desktop, Refusal};
use video::{Encoder, Settings};
use wire::remote::Can;

use super::linux::Screen as X11;
use crate::kit::{Board, Closed, Kit, Lost, Missing, Pressed, Showing, Tell, Told};

/// The service hands over what was remembered in this.
pub const TOKEN: &str = "OUTPOST_RESTORE_TOKEN";
/// Somebody at the device has so long to answer.
const ANSWER_WITHIN: Duration = Duration::from_secs(60);
/// What does not work now is tried again after this long.
const AGAIN: Duration = Duration::from_secs(2);

/// Linux' number for it.
const LEFT_SHIFT: i32 = 42;

const WAITING: &str = "Waiting for someone at the device to allow this";
const LOCKED: &str =
    "The device is locked, and its desktop shows nothing until somebody unlocks it there";
const ENDED: &str = "Somebody at the device ended it, or its monitors have changed";
const LOOKING_ONLY: &str = "Whoever allowed this at the device did not allow control, which GNOME \
     has a switch for in its question: Allow Remote Interaction.";

/// What somebody allowed.
struct Allowed {
    desktop: Desktop,
    cast: Cast,
}

enum Stand {
    /// It can be asked, from this time on; and why it has to be again.
    Free(Instant, String),
    /// It is being asked. Whether somebody has to answer that.
    Asking(bool),
    Allowed(Arc<Allowed>),
    /// It is not asked again.
    Over(String),
}

struct Inside {
    stand: Mutex<Stand>,
    token: Mutex<Option<String>>,
    tell: Mutex<Option<Tell>>,
}

fn held<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

/// GNOME ends whatever looks at it when it locks its screen, and lets nobody
/// begin again before it is unlocked.
fn is_locked() -> bool {
    env::var("XDG_SESSION_ID").is_ok_and(|session| service::logins::is_locked(&session))
}

pub struct Screen(Arc<Inside>);

impl Screen {
    pub fn new() -> Self {
        let token = env::var(TOKEN).ok().filter(|t| !t.is_empty());
        Self(Arc::new(Inside {
            stand: Mutex::new(Stand::Free(Instant::now(), String::new())),
            token: Mutex::new(token),
            tell: Mutex::default(),
        }))
    }
}

impl Inside {
    fn tell(&self, told: Told) {
        if let Some(tell) = &*held(&self.tell) {
            tell(told);
        }
    }

    /// Keeps this for the next time, or knows that what there was is of no use.
    fn keep(&self, token: Option<String>) {
        let was = std::mem::replace(&mut *held(&self.token), token.clone());
        if was != token {
            self.tell(Told::Token(token.unwrap_or_default()));
        }
    }

    fn allowed(&self) -> Option<Arc<Allowed>> {
        match &*held(&self.stand) {
            Stand::Allowed(allowed) => Some(allowed.clone()),
            _ => None,
        }
    }

    /// Asks, and waits for the answer.
    fn ask(self: &Arc<Self>) {
        let token = held(&self.token).clone();
        let asked = Desktop::ask(token.as_deref(), ANSWER_WITHIN, || {
            *held(&self.stand) = Stand::Asking(true);
            self.keep(None);
        });
        let stand = match asked {
            Ok(desktop) => {
                // Looking only is not remembered where more could be allowed: the
                // next session asks again.
                let all = desktop.may_type && desktop.may_point;
                let is_all = all || !portal::can_ask().unwrap_or(false);
                self.keep(desktop.token.clone().filter(|_| is_all));
                match open(desktop) {
                    Ok(allowed) => Stand::Allowed(Arc::new(allowed)),
                    Err(e) => Stand::Free(Instant::now() + AGAIN, e),
                }
            }
            Err(e @ (Refusal::No | Refusal::Nobody)) => Stand::Over(e.to_string()),
            Err(Refusal::Impossible(why)) => {
                let why = if is_locked() { LOCKED.into() } else { why };
                Stand::Free(Instant::now() + AGAIN, why)
            }
        };
        *held(&self.stand) = stand;
        self.tell(Told::Changed);
    }

    /// What there is, or why there is nothing; and has somebody asked if that
    /// is all that is missing.
    fn look(self: &Arc<Self>) -> Result<Vec<Display>, Error> {
        let mut stand = held(&self.stand);
        if let Stand::Allowed(allowed) = &*stand {
            if !allowed.desktop.is_closed() {
                match allowed.cast.displays() {
                    Ok(displays) => return Ok(displays),
                    // Something else than the desktop has ended it.
                    Err(e) => {
                        *stand = Stand::Free(Instant::now() + AGAIN, e.to_string());
                    }
                }
            } else if is_locked() {
                *stand = Stand::Free(Instant::now() + AGAIN, LOCKED.into());
            } else {
                *stand = Stand::Over(ENDED.into());
            }
        }
        let why = match &*stand {
            Stand::Free(at, _) if Instant::now() >= *at => {
                // What it was before is said until there is something else.
                let this = self.clone();
                *stand = Stand::Asking(false);
                thread::spawn(move || this.ask());
                String::new()
            }
            Stand::Free(_, why) | Stand::Over(why) => why.clone(),
            Stand::Asking(true) => WAITING.into(),
            Stand::Asking(false) | Stand::Allowed(_) => String::new(),
        };
        Err(Error::Failed(why))
    }
}

fn open(desktop: Desktop) -> Result<Allowed, String> {
    let screens: Vec<Seen> = desktop
        .streams
        .iter()
        .map(|s| Seen {
            node: s.node,
            x: s.x,
            y: s.y,
            width: s.width,
            height: s.height,
        })
        .collect();
    let pictures = desktop.pictures().map_err(|e| e.to_string())?;
    let cast = Cast::new(pictures, &screens).map_err(|e| e.to_string())?;
    // A device without a keyboard of its own gives its windows one with the first
    // key, which they would miss. This one writes nothing.
    if desktop.may_type {
        let _ = desktop.key(LEFT_SHIFT, true);
        let _ = desktop.key(LEFT_SHIFT, false);
    }
    Ok(Allowed { desktop, cast })
}

/// Takes input as soon as somebody has allowed it.
struct Hand {
    inside: Arc<Inside>,
    through: Through,
}

impl Input for Hand {
    fn act(&mut self, act: Act) -> Result<(), input::Error> {
        // Nobody sees yet where it would go.
        let Some(allowed) = self.inside.allowed() else {
            return Ok(());
        };
        let place = |x, y| allowed.cast.spot(x, y).map(|s| (s.node, s.x, s.y));
        self.through.act(&allowed.desktop, &place, act)
    }

    fn block(&mut self, on: bool) -> Result<(), input::Error> {
        if on {
            Err(input::Error("a Wayland desktop has nothing for it".into()))
        } else {
            Ok(())
        }
    }

    fn is_blocked(&mut self) -> bool {
        false
    }
}

impl Kit for Screen {
    fn begin(&self, tell: Tell) {
        *held(&self.0.tell) = Some(tell);
    }

    fn cannot_show(&self) -> Option<String> {
        let possible = capture::has_pipewire().map_err(|e| e.to_string());
        possible.and_then(|()| portal::can_ask()).err()
    }

    fn asks(&self) -> bool {
        held(&self.0.token).is_none() && !portal::is_approved()
    }

    fn displays(&self) -> Result<Vec<Display>, Error> {
        self.0.look()
    }

    fn missing(&self) -> Missing {
        match &*held(&self.0.stand) {
            Stand::Asking(true) => Missing::Asked,
            Stand::Over(_) => Missing::Over,
            Stand::Free(..) => Missing::Now,
            Stand::Asking(false) | Stand::Allowed(_) => Missing::Soon,
        }
    }

    fn open(&self, display: u32) -> Result<Box<dyn Source>, Error> {
        match self.0.allowed() {
            Some(allowed) => allowed.cast.open(display),
            None => Err(Error::Lost("nobody has allowed it".into())),
        }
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
        let allowed = self.0.allowed();
        let control = |may: fn(&Desktop) -> bool| match &allowed {
            Some(allowed) if may(&allowed.desktop) => Ok(()),
            Some(_) => Err(LOOKING_ONLY.to_owned()),
            None => match portal::can_ask() {
                Ok(false) => Err("This desktop lets nobody control it from elsewhere.".into()),
                _ => Ok(()),
            },
        };
        match what {
            Can::Control => control(|d| d.may_point && d.may_type),
            Can::TypeClipboard | Can::SendCredentials => control(|d| d.may_type),
            Can::ShareClipboard | Can::ClipboardPictures => match &allowed {
                Some(allowed) if allowed.desktop.clipboard().is_none() => Err(
                    "Whoever allowed this at the device did not allow the clipboard, or its \
                         desktop does not share it."
                        .into(),
                ),
                _ => Ok(()),
            },
            Can::BlockInput => Err("A Wayland desktop lets no program do that.".into()),
            Can::BlankScreens => Err("A Wayland desktop lets no program cover its screens.".into()),
            Can::StayAwake => Ok(()),
            Can::DropTargets => {
                Err("A Wayland desktop does not say what is under the pointer.".into())
            }
            Can::ShowScreen if env::var_os("DISPLAY").is_none_or(|d| d.is_empty()) => {
                Err("This desktop shows no windows of programs for X11.".into())
            }
            _ => X11.can(what),
        }
    }

    fn input(&self) -> Box<dyn Input + Send> {
        Box::new(Hand {
            inside: self.0.clone(),
            through: Through::default(),
        })
    }

    fn cover(&self, _lost: Lost) -> Result<Box<dyn Send>, String> {
        Err("a Wayland desktop has nothing for it".into())
    }

    fn stay_awake(&self) -> Result<Box<dyn Send>, String> {
        let awake = portal::Awake::new().map_err(|e| e.to_string())?;
        Ok(Box::new(awake))
    }

    fn clipboard(&self, hear: Hear) -> Result<Box<dyn Clipboard>, String> {
        let inside = self.0.clone();
        let now = move || inside.allowed()?.desktop.clipboard();
        Ok(open_portal(Box::new(now), hear))
    }

    fn listen(&self) -> Result<Box<dyn sound::Source>, String> {
        X11.listen()
    }

    fn board(&self, title: &str, closed: Closed) -> Result<Box<dyn Board>, String> {
        X11.board(title, closed)
    }

    fn panel(&self, card: Card, pressed: Pressed) -> Result<Box<dyn Showing>, String> {
        X11.panel(card, pressed)
    }

    fn meets(&self) -> bool {
        true
    }

    fn prompts(&self) -> Box<dyn Prompts> {
        sign_in::open()
    }

    fn below(&self, _x: i32, _y: i32) -> Below {
        Below::Nowhere
    }
}
