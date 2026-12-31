// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A Wayland desktop's screens, mouse, keyboard and clipboard, as far as
//! somebody at the device allows them. The desktop asks that person; what they
//! want remembered is a token, with which it does not ask again.

use std::{
    collections::HashMap,
    os::fd::OwnedFd,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, TryRecvError},
    },
    time::{Duration, Instant},
};

use zbus::{OwnedObjectPath, OwnedVariant, Variant};

use crate::{Answer, Error, Options, Part, Portal, Said, token};

const REMOTE: &str = "org.freedesktop.portal.RemoteDesktop";
const SCREENS: &str = "org.freedesktop.portal.ScreenCast";
const CLIPBOARD: &str = "org.freedesktop.portal.Clipboard";

/// The portal's numbers.
const KEYBOARD: u32 = 1;
const POINTER: u32 = 2;
const MONITORS: u32 = 1;
const WINDOWS: u32 = 2;
/// The cursor beside the pictures, and in them.
const CURSOR_BESIDE: u32 = 4;
const CURSOR_WITHIN: u32 = 2;
/// Until somebody takes it back.
const FOR_GOOD: u32 = 2;
/// Everything but the question itself is answered by a program.
const SOON: Duration = Duration::from_secs(10);

/// Why nothing can be seen.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    /// This desktop has nothing for it, or it does not work.
    #[error("{0}")]
    Impossible(String),
    #[error("Somebody at the device said no")]
    No,
    #[error("Nobody at the device allowed it in time")]
    Nobody,
}

impl From<Error> for Refusal {
    fn from(e: Error) -> Self {
        Self::Impossible(e.0)
    }
}

/// One screen's pictures, by PipeWire's number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Screen {
    pub node: u32,
    /// Where it is on the desktop, and how large, in the desktop's own units.
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Whether the desktop can be asked at all; if not, why, for people. The
/// second: whether that would be for the mouse and the keyboard too.
pub fn can_ask() -> Result<bool, String> {
    const NONE: &str = "This desktop has no portal that shows its screens";
    let kinds = |interface: &str, what: &str| -> Result<u32, Error> {
        Portal::open()?.part(interface)?.property(what)
    };
    match kinds(SCREENS, "AvailableSourceTypes") {
        Ok(kinds) if kinds & MONITORS != 0 => {}
        Ok(_) => return Err(NONE.into()),
        Err(e) => return Err(format!("{NONE}: {e}")),
    }
    Ok(kinds(REMOTE, "AvailableDeviceTypes").unwrap_or(0) & POINTER != 0)
}

/// Hears once that it is over, and whether it is.
type Closed = Box<(Mutex<Closing>, AtomicBool)>;
type Closing = Receiver<HashMap<String, OwnedVariant>>;

/// Whether KDE's desktop was told beforehand to let programs do this without a
/// question, which is a permission of its own there.
pub fn is_approved() -> bool {
    let asked = || -> Result<bool, Error> {
        let store = Part::of(
            "org.freedesktop.impl.portal.PermissionStore",
            "/org/freedesktop/impl/portal/PermissionStore",
            "org.freedesktop.impl.portal.PermissionStore",
        )?;
        let (who, _): (HashMap<String, Vec<String>>, OwnedVariant) =
            store.call("Lookup", &("kde-authorized", "remote-desktop"))?;
        Ok(who
            .get("")
            .is_some_and(|said| said.iter().any(|s| s == "yes")))
    };
    asked().unwrap_or(false)
}

/// What somebody allowed, until this is dropped.
pub struct Desktop {
    portal: Portal,
    session: OwnedObjectPath,
    remote: Part,
    clipboard: Option<Part>,
    closed: Closed,
    pub streams: Vec<Screen>,
    pub may_type: bool,
    pub may_point: bool,
    /// The cursor is told by itself, and not in the pictures.
    pub cursor_beside: bool,
    /// For the next time.
    pub token: Option<String>,
}

fn is_there(answer: &Asking) -> Result<Answer, Refusal> {
    match answer.0.wait(answer.1)? {
        Said::Yes(answer) => Ok(answer),
        Said::No => Err(Refusal::No),
        Said::NotYet => Err(Refusal::Nobody),
    }
}

struct Asking(crate::Asked, Duration);

fn get<T: TryFrom<OwnedVariant>>(answer: &mut Answer, name: &str) -> Option<T> {
    T::try_from(answer.remove(name)?).ok()
}

/// `(ua{sv})`, as it comes.
type Raw = (u32, HashMap<String, OwnedVariant>);

fn stream((node, mut about): Raw) -> Screen {
    let mut pair = |name: &str| get::<(i32, i32)>(&mut about, name).unwrap_or_default();
    let ((x, y), (width, height)) = (pair("position"), pair("size"));
    Screen {
        node,
        x,
        y,
        width,
        height,
    }
}

impl Desktop {
    /// Asks for all monitors, the mouse, the keyboard and the clipboard, and
    /// waits `within` for somebody to answer, unless a `token` already has.
    /// `waiting` is told once that is so.
    pub fn ask(
        token: Option<&str>,
        within: Duration,
        waiting: impl FnOnce(),
    ) -> Result<Self, Refusal> {
        match Self::try_with(token, within, waiting) {
            // One the desktop does not know any more is worth nothing, and one it
            // cannot even read is refused.
            Err((_, Some(waiting))) if token.is_some() => {
                Self::try_with(None, within, waiting).map_err(|(why, _)| why)
            }
            done => done.map_err(|(why, _)| why),
        }
    }

    fn try_with<W: FnOnce()>(
        with: Option<&str>,
        within: Duration,
        waiting: W,
    ) -> Result<Self, (Refusal, Option<W>)> {
        let portal = match Portal::open() {
            Ok(portal) => portal,
            Err(e) => return Err((e.into(), None)),
        };
        let begun = match begin(&portal, with) {
            Ok(begun) => begun,
            Err(e) => return Err((e, Some(waiting))),
        };
        let done = begun.finish(portal.clone(), within, waiting);
        done.map_err(|e| (e, None))
    }

    /// Whether it still holds: somebody may have ended it at the device, and
    /// some desktops do when they lock their screen.
    pub fn is_closed(&self) -> bool {
        is_closed(&self.closed)
    }

    /// PipeWire, with just those streams in it. Each time another connection.
    pub fn pictures(&self) -> Result<OwnedFd, Error> {
        pictures(&self.portal, &self.session)
    }

    // Each waits until it is done: the portal does what it is told at once on
    // several threads, in no order.

    /// To a place within a stream, in the desktop's units.
    pub fn point(&self, stream: u32, x: f64, y: f64) -> Result<(), Error> {
        let body = (&self.session, Options::new(), stream, x, y);
        self.remote.call("NotifyPointerMotionAbsolute", &body)
    }

    pub fn point_by(&self, x: f64, y: f64) -> Result<(), Error> {
        let body = (&self.session, Options::new(), x, y);
        self.remote.call("NotifyPointerMotion", &body)
    }

    /// By Linux' number.
    pub fn button(&self, button: i32, down: bool) -> Result<(), Error> {
        let body = (&self.session, Options::new(), button, u32::from(down));
        self.remote.call("NotifyPointerButton", &body)
    }

    /// In whole notches, down the page or to the right.
    pub fn wheel(&self, across: bool, notches: i32) -> Result<(), Error> {
        let body = (&self.session, Options::new(), u32::from(across), notches);
        self.remote.call("NotifyPointerAxisDiscrete", &body)
    }

    /// By Linux' number for its place on the keyboard.
    pub fn key(&self, code: i32, down: bool) -> Result<(), Error> {
        let body = (&self.session, Options::new(), code, u32::from(down));
        self.remote.call("NotifyKeyboardKeycode", &body)
    }

    /// By what it writes, as X calls that.
    pub fn symbol(&self, symbol: i32, down: bool) -> Result<(), Error> {
        let body = (&self.session, Options::new(), symbol, u32::from(down));
        self.remote.call("NotifyKeyboardKeysym", &body)
    }

    /// Its clipboard, if that was allowed.
    pub fn clipboard(&self) -> Option<Clipboard> {
        Some(Clipboard {
            part: self.clipboard.as_ref()?.clone(),
            session: self.session.clone(),
        })
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        self.portal.close(self.session.as_str());
    }
}

struct Begun {
    session: OwnedObjectPath,
    cursor_beside: bool,
}

fn soon(asked: Result<crate::Asked, Error>) -> Result<Answer, Refusal> {
    match is_there(&Asking(asked?, SOON)) {
        Err(Refusal::Nobody) => Err(Refusal::Impossible(
            "The desktop's portal does not answer.".into(),
        )),
        done => done,
    }
}

fn create(portal: &Portal, interface: &'static str) -> Result<OwnedObjectPath, Refusal> {
    let mut options = Options::new();
    options.insert("session_handle_token", token().into());
    let mut made = soon(portal.ask(interface, "CreateSession", options, |o| (o,)))?;
    get::<String>(&mut made, "session_handle")
        .and_then(|s| OwnedObjectPath::try_from(s).ok())
        .ok_or_else(|| Refusal::Impossible("The desktop's portal gave no session.".into()))
}

/// Hears from now on that the session is over.
fn listen(portal: &Portal, session: &OwnedObjectPath) -> Result<Closed, Error> {
    let about = portal.at(session.as_str(), "org.freedesktop.portal.Session")?;
    let closed = Mutex::new(about.listen("Closed")?);
    Ok(Box::new((closed, AtomicBool::new(false))))
}

fn is_closed((closed, is): &(Mutex<Closing>, AtomicBool)) -> bool {
    let said = closed.lock().unwrap_or_else(PoisonError::into_inner);
    if !matches!(said.try_recv(), Err(TryRecvError::Empty)) {
        is.store(true, Ordering::Relaxed);
    }
    is.load(Ordering::Relaxed)
}

fn pictures(portal: &Portal, session: &OwnedObjectPath) -> Result<OwnedFd, Error> {
    let screens = portal.part(SCREENS)?;
    let fd: zbus::OwnedFd = screens.call("OpenPipeWireRemote", &(session, Options::new()))?;
    Ok(fd.into())
}

/// What somebody allowed to be seen.
fn screens(answer: &mut Answer) -> Result<Vec<Screen>, Refusal> {
    let streams: Vec<Raw> = get(answer, "streams").unwrap_or_default();
    if streams.is_empty() {
        let why = "The desktop allowed it, but shows no screen.";
        return Err(Refusal::Impossible(why.into()));
    }
    Ok(streams.into_iter().map(stream).collect())
}

fn begin(portal: &Portal, with: Option<&str>) -> Result<Begun, Refusal> {
    let session = create(portal, REMOTE)?;
    let done = choose(portal, &session, with);
    done.inspect_err(|_| portal.close(session.as_str()))
        .map(|cursor_beside| Begun {
            session,
            cursor_beside,
        })
}

/// A monitor of GNOME's: its names, its modes, and more about it.
type Monitor = (
    (String, String, String, String),
    Vec<(String, i32, i32, f64, f64, Vec<f64>, Answer)>,
    Answer,
);
/// A part of its desktop: place, scale, turned how, whether it is the primary
/// one, the monitors that show it, and more about it.
type Shows = (
    i32,
    i32,
    f64,
    u32,
    bool,
    Vec<(String, String, String, String)>,
    Answer,
);

/// GNOME tells of the cursor without end on every monitor but the first if it
/// is to do so beside the pictures, and what changes there is hardly ever sent.
/// Seen with version 46, by any program.
fn forgets_pictures() -> bool {
    let name = "org.gnome.Mutter.DisplayConfig";
    let state = Part::of(name, "/org/gnome/Mutter/DisplayConfig", name)
        .and_then(|part| part.call("GetCurrentState", &()));
    let state: Result<(u32, Vec<Monitor>, Vec<Shows>, Answer), _> = state;
    state.is_ok_and(|(_, _, shows, _)| shows.len() > 1)
}

/// What is asked for. Whether the cursor comes by itself.
fn choose(portal: &Portal, session: &OwnedObjectPath, with: Option<&str>) -> Result<bool, Refusal> {
    let mut options = Options::new();
    options.insert("types", (KEYBOARD | POINTER).into());
    // Older ones ask each time.
    if portal.version(REMOTE).unwrap_or(0) >= 2 {
        options.insert("persist_mode", FOR_GOOD.into());
        if let Some(with) = with {
            options.insert("restore_token", Variant::from(with.to_owned()));
        }
    }
    soon(portal.ask(REMOTE, "SelectDevices", options, |o| (session, o)))?;
    let cursors: u32 = portal
        .part(SCREENS)?
        .property("AvailableCursorModes")
        .unwrap_or(0);
    let can = |mode| cursors & mode != 0;
    let beside = can(CURSOR_BESIDE) && !(can(CURSOR_WITHIN) && forgets_pictures());
    let mut options = Options::new();
    options.insert("types", MONITORS.into());
    options.insert("multiple", true.into());
    let cursor = if beside { CURSOR_BESIDE } else { CURSOR_WITHIN };
    if cursors & cursor != 0 {
        options.insert("cursor_mode", cursor.into());
    }
    soon(portal.ask(SCREENS, "SelectSources", options, |o| (session, o)))?;
    Ok(beside)
}

impl Begun {
    fn finish(
        self,
        portal: Portal,
        within: Duration,
        waiting: impl FnOnce(),
    ) -> Result<Desktop, Refusal> {
        let session = self.session;
        let clipboard = portal.part(CLIPBOARD).ok().filter(|part| {
            let asked: Result<(), _> = part.call("RequestClipboard", &(&session, Options::new()));
            asked.is_ok()
        });
        let end = |e: Refusal| {
            portal.close(session.as_str());
            e
        };
        let closed = listen(&portal, &session).map_err(|e| end(e.into()))?;
        let remote = portal.part(REMOTE).map_err(|e| end(e.into()))?;
        let asked = portal.ask(REMOTE, "Start", Options::new(), |o| (&session, "", o));
        let asked = asked.map_err(|e| end(e.into()))?;
        let began = Instant::now();
        // Without a question this is answered at once.
        let quick = Duration::from_millis(500).min(within);
        let mut said = asked.wait(quick).map_err(|e| end(e.into()))?;
        if matches!(said, Said::NotYet) {
            waiting();
            let left = within.saturating_sub(began.elapsed());
            said = asked.wait(left).map_err(|e| end(e.into()))?;
        }
        let mut answer = match said {
            Said::Yes(answer) => answer,
            Said::No => return Err(end(Refusal::No)),
            Said::NotYet => {
                asked.take_back();
                return Err(end(Refusal::Nobody));
            }
        };
        let streams = screens(&mut answer).map_err(end)?;
        let devices: u32 = get(&mut answer, "devices").unwrap_or(0);
        let shared: bool = get(&mut answer, "clipboard_enabled").unwrap_or(false);
        Ok(Desktop {
            remote,
            clipboard: clipboard.filter(|_| shared),
            closed,
            streams,
            may_type: devices & KEYBOARD != 0,
            may_point: devices & POINTER != 0,
            cursor_beside: self.cursor_beside,
            token: get(&mut answer, "restore_token"),
            session,
            portal,
        })
    }
}

/// The clipboard of a desktop that allowed it.
#[derive(Clone)]
pub struct Clipboard {
    part: Part,
    session: OwnedObjectPath,
}

/// What it says.
type Changed = (OwnedObjectPath, HashMap<String, OwnedVariant>);
type Wanted = (OwnedObjectPath, String, u32);

/// A monitor or a window that somebody chose to show, until this is dropped.
pub struct Shown {
    portal: Portal,
    session: OwnedObjectPath,
    closed: Closed,
    pub screens: Vec<Screen>,
}

impl Shown {
    /// Has the desktop ask which, and waits `within` for the answer. The cursor is
    /// in the pictures.
    pub fn ask(within: Duration) -> Result<Self, Refusal> {
        let portal = Portal::open()?;
        let session = create(&portal, SCREENS)?;
        let done = Self::choose(&portal, &session, within);
        match done {
            Ok((closed, screens)) => Ok(Self {
                portal,
                session,
                closed,
                screens,
            }),
            Err(e) => {
                portal.close(session.as_str());
                Err(e)
            }
        }
    }

    fn choose(
        portal: &Portal,
        session: &OwnedObjectPath,
        within: Duration,
    ) -> Result<(Closed, Vec<Screen>), Refusal> {
        let part = portal.part(SCREENS)?;
        let kinds: u32 = part.property("AvailableSourceTypes").unwrap_or(MONITORS);
        let cursors: u32 = part.property("AvailableCursorModes").unwrap_or(0);
        let mut options = Options::new();
        options.insert("types", (kinds & (MONITORS | WINDOWS)).into());
        if cursors & CURSOR_WITHIN != 0 {
            options.insert("cursor_mode", CURSOR_WITHIN.into());
        }
        soon(portal.ask(SCREENS, "SelectSources", options, |o| (session, o)))?;
        let closed = listen(portal, session)?;
        let asked = portal.ask(SCREENS, "Start", Options::new(), |o| (session, "", o))?;
        match asked.wait(within)? {
            Said::Yes(mut answer) => Ok((closed, screens(&mut answer)?)),
            Said::No => Err(Refusal::No),
            Said::NotYet => {
                asked.take_back();
                Err(Refusal::Nobody)
            }
        }
    }

    pub fn is_closed(&self) -> bool {
        is_closed(&self.closed)
    }

    /// PipeWire, with just that in it.
    pub fn pictures(&self) -> Result<OwnedFd, Error> {
        pictures(&self.portal, &self.session)
    }
}

impl Drop for Shown {
    fn drop(&mut self) {
        self.portal.close(self.session.as_str());
    }
}

/// Some desktops give one that would rather fail than wait.
fn waits(fd: zbus::OwnedFd) -> Result<OwnedFd, Error> {
    let fd = OwnedFd::from(fd);
    rustix::io::ioctl_fionbio(&fd, false).map_err(|e| Error(e.to_string()))?;
    Ok(fd)
}

impl Clipboard {
    /// Whether it is that of the same session.
    pub fn is_same(&self, other: &Self) -> bool {
        self.session == other.session
    }

    /// Whenever something else is copied: in which forms there is some, and
    /// whether it is ours.
    pub fn changes(&self) -> Result<Receiver<Changed>, Error> {
        self.part.listen("SelectionOwnerChanged")
    }

    /// The forms that such a change names; `None`: it is ours.
    pub fn forms((_, mut about): Changed) -> Option<Vec<String>> {
        if get::<bool>(&mut about, "session_is_owner").unwrap_or(false) {
            return None;
        }
        // In a structure of its own, or without.
        let forms = about.remove("mime_types")?;
        let within = forms
            .try_clone()
            .ok()
            .and_then(|f| <(Vec<String>,)>::try_from(f).ok());
        within
            .map(|(forms,)| forms)
            .or_else(|| Vec::<String>::try_from(forms).ok())
    }

    /// Whenever somebody pastes what is ours: in which form, and which time that
    /// is.
    pub fn wishes(&self) -> Result<Receiver<Wanted>, Error> {
        self.part.listen("SelectionTransfer")
    }

    /// We have something, in these forms.
    pub fn offer(&self, forms: &[&str]) -> Result<(), Error> {
        let mut options = Options::new();
        let forms: Vec<String> = forms.iter().map(|&f| f.to_owned()).collect();
        options.insert("mime_types", forms.into());
        self.part.call("SetSelection", &(&self.session, options))
    }

    /// Where what is on it can be read from.
    pub fn read(&self, form: &str) -> Result<OwnedFd, Error> {
        waits(self.part.call("SelectionRead", &(&self.session, form))?)
    }

    /// Where what was pasted is to be written to.
    pub fn write(&self, time: u32) -> Result<OwnedFd, Error> {
        waits(self.part.call("SelectionWrite", &(&self.session, time))?)
    }

    pub fn wrote(&self, time: u32, all: bool) {
        let body = (&self.session, time, all);
        let _: Result<(), _> = self.part.call("SelectionWriteDone", &body);
    }
}
