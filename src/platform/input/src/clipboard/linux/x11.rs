// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The clipboard of an X server. Nobody keeps what is on it: whoever copied
//! something is asked for it, and we are, for what was put there.

use std::{
    hash::{DefaultHasher, Hash, Hasher},
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use x11rb::{
    COPY_DEPTH_FROM_PARENT,
    connection::{Connection as _, RequestConnection as _},
    errors::ReplyOrIdError,
    protocol::{
        Event,
        xfixes::{ConnectionExt as _, SelectionEventMask},
        xproto::{
            Atom, AtomEnum, ChangeWindowAttributesAux, ClientMessageEvent, ConnectionExt as _,
            CreateWindowAux, EventMask, GetPropertyReply, PropMode, Property, PropertyNotifyEvent,
            SELECTION_NOTIFY_EVENT, SelectionNotifyEvent, SelectionRequestEvent, Timestamp, Window,
            WindowClass,
        },
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

use super::super::{Clipboard, Copied, Hear, MOST, MOST_PICTURE, Put};
use crate::Error;

/// How long a program has to say what it copied, when somebody waits for it.
const PATIENCE: Duration = Duration::from_secs(2);
/// More than this goes to another program in parts of this size.
const PART: usize = 256 * 1024;
/// So many programs may be fetching something at once.
const FETCHING: usize = 16;

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        CLIPBOARD,
        TARGETS,
        TIMESTAMP,
        INCR,
        UTF8_STRING,
        TEXT,
        PLAIN: b"text/plain",
        PLAIN_UTF8: b"text/plain;charset=utf-8",
        PNG: b"image/png",
        // Password managers say so that nobody is to keep it.
        SECRET: b"x-kde-passwordManagerHint",
        OUTPOST_CLIPBOARD,
        OUTPOST_WAKE,
    }
}

fn failed(what: &str) -> impl Fn(ReplyOrIdError) -> Error + '_ {
    move |e| Error(format!("{what}: {e}"))
}

/// A connection with a window that nobody sees.
struct Seat {
    server: RustConnection,
    window: Window,
    atoms: Atoms,
}

impl Seat {
    fn new() -> Result<Self, Error> {
        let (server, screen) =
            x11rb::connect(None).map_err(|e| Error(format!("the display: {e}")))?;
        let made = || -> Result<(Window, Atoms), ReplyOrIdError> {
            let atoms = Atoms::new(&server)?.reply()?;
            let root = server.setup().roots[screen].root;
            let window = server.generate_id()?;
            let about = CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE);
            server
                .create_window(
                    COPY_DEPTH_FROM_PARENT,
                    window,
                    root,
                    0,
                    0,
                    1,
                    1,
                    0,
                    WindowClass::INPUT_OUTPUT,
                    0,
                    &about,
                )?
                .check()?;
            Ok((window, atoms))
        };
        let (window, atoms) = made().map_err(failed("the clipboard"))?;
        Ok(Self {
            server,
            window,
            atoms,
        })
    }

    /// Has whoever copied something write it to our window in this form.
    fn ask(&self, form: Atom, at: Timestamp) -> Result<(), ReplyOrIdError> {
        let ours = self.atoms.OUTPOST_CLIPBOARD;
        self.server.delete_property(self.window, ours)?;
        self.server
            .convert_selection(self.window, self.atoms.CLIPBOARD, form, ours, at)?;
        self.server.flush()?;
        Ok(())
    }

    /// Takes what was written there, which tells that there is room for more.
    fn take(&self) -> Result<GetPropertyReply, ReplyOrIdError> {
        let ours = self.atoms.OUTPOST_CLIPBOARD;
        let all = u32::MAX / 4;
        let read = self
            .server
            .get_property(true, self.window, ours, AtomEnum::ANY, 0, all)?
            .reply()?;
        self.server.flush()?;
        Ok(read)
    }
}

/// What is being asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    /// In which forms there is something.
    Forms,
    Text,
    Picture,
}

/// Asking whoever copied something for it, one answer after the other.
#[derive(Default)]
struct Asking {
    now: Option<Form>,
    /// Somebody asks for it by hand, whatever it is marked as.
    by_hand: bool,
    at: Timestamp,
    /// It comes in parts, of which these have come. More than is wanted is
    /// taken and forgotten, or the other program would wait.
    parts: Option<Vec<u8>>,
}

impl Asking {
    fn begin(&mut self, seat: &Seat, at: Timestamp) -> Result<(), ReplyOrIdError> {
        (self.now, self.at, self.parts) = (Some(Form::Forms), at, None);
        seat.ask(seat.atoms.TARGETS, at)
    }

    /// The other program has answered. `None`: there is more to come.
    fn answered(
        &mut self,
        seat: &Seat,
        event: &SelectionNotifyEvent,
    ) -> Result<Option<Option<Copied>>, ReplyOrIdError> {
        let Some(form) = self.now else {
            return Ok(None);
        };
        if event.requestor != seat.window || event.property == x11rb::NONE {
            self.now = None;
            return Ok(Some(None));
        }
        let read = seat.take()?;
        if read.type_ == seat.atoms.INCR {
            self.parts = Some(Vec::new());
            return Ok(None);
        }
        if form != Form::Forms {
            self.now = None;
            return Ok(Some(copied(form, read.value)));
        }
        let forms: Vec<Atom> = read.value32().into_iter().flatten().collect();
        let has = |form: Atom| forms.contains(&form);
        let next = if has(seat.atoms.SECRET) && !self.by_hand {
            None
        } else if has(seat.atoms.UTF8_STRING) {
            Some((Form::Text, seat.atoms.UTF8_STRING))
        } else if has(seat.atoms.PNG) {
            Some((Form::Picture, seat.atoms.PNG))
        } else {
            None
        };
        self.now = next.map(|(form, _)| form);
        let Some((_, form)) = next else {
            return Ok(Some(None));
        };
        seat.ask(form, self.at)?;
        Ok(None)
    }

    /// A part of it may have come.
    fn part(
        &mut self,
        seat: &Seat,
        event: &PropertyNotifyEvent,
    ) -> Result<Option<Option<Copied>>, ReplyOrIdError> {
        let ours = event.window == seat.window
            && event.atom == seat.atoms.OUTPOST_CLIPBOARD
            && event.state == Property::NEW_VALUE;
        let (Some(form), Some(parts), true) = (self.now, &mut self.parts, ours) else {
            return Ok(None);
        };
        let read = seat.take()?;
        if read.value.is_empty() {
            self.now = None;
            let whole = self.parts.take().unwrap_or_default();
            return Ok(Some(copied(form, whole)));
        }
        if parts.len() <= MOST_PICTURE {
            parts.extend(read.value);
        }
        Ok(None)
    }
}

fn copied(form: Form, data: Vec<u8>) -> Option<Copied> {
    match form {
        Form::Forms => None,
        Form::Text if data.len() > MOST => Some(Copied::TooLarge),
        // Some end it with a zero.
        Form::Text => String::from_utf8(data)
            .ok()
            .map(|text| text.trim_end_matches('\0').to_owned())
            .filter(|text| !text.is_empty())
            .map(Copied::Text),
        Form::Picture if data.len() > MOST_PICTURE => Some(Copied::PictureTooLarge),
        Form::Picture => Some(Copied::Picture(data)),
    }
}

/// What is on the clipboard now; `None` if that is neither text nor a picture.
fn now() -> Result<Option<Copied>, Error> {
    let seat = Seat::new()?;
    let what = failed("the clipboard");
    let owner = || -> Result<Window, ReplyOrIdError> {
        let owner = seat.server.get_selection_owner(seat.atoms.CLIPBOARD)?;
        Ok(owner.reply()?.owner)
    };
    if owner().map_err(&what)? == x11rb::NONE {
        return Ok(None);
    }
    let mut asking = Asking {
        by_hand: true,
        ..Asking::default()
    };
    asking.begin(&seat, x11rb::CURRENT_TIME).map_err(&what)?;
    let until = Instant::now() + PATIENCE;
    while Instant::now() < until {
        let event = seat.server.poll_for_event().map_err(|e| what(e.into()))?;
        let said = match event {
            Some(Event::SelectionNotify(e)) => asking.answered(&seat, &e),
            Some(Event::PropertyNotify(e)) => asking.part(&seat, &e),
            Some(_) => continue,
            None => {
                thread::sleep(Duration::from_millis(5));
                continue;
            }
        };
        if let Some(copied) = said.map_err(&what)? {
            return Ok(copied);
        }
    }
    Err(Error("whoever copied something does not say what".into()))
}

/// Tells of what is copied from now on.
pub fn open(hear: Hear) -> Result<Box<dyn Clipboard>, Error> {
    let seat = Arc::new(Seat::new()?);
    let begin = || -> Result<(), ReplyOrIdError> {
        seat.server.xfixes_query_version(5, 0)?.reply()?;
        seat.server
            .xfixes_select_selection_input(
                seat.window,
                seat.atoms.CLIPBOARD,
                SelectionEventMask::SET_SELECTION_OWNER,
            )?
            .check()?;
        Ok(())
    };
    begin().map_err(failed("the clipboard"))?;
    let (put, puts) = mpsc::channel();
    let listening = Listening {
        put: Some(put),
        seat: seat.clone(),
        thread: Some(thread::spawn(move || {
            let mut keeper = Keeper {
                seat,
                puts,
                hear,
                asking: Asking::default(),
                has: None,
                since: x11rb::CURRENT_TIME,
                known: None,
                fetching: Vec::new(),
            };
            if let Err(e) = keeper.run() {
                tracing::warn!(error = %e, "the clipboard is not shared any more");
            }
        })),
    };
    Ok(Box::new(listening))
}

struct Listening {
    /// Nobody puts anything any more once it is gone.
    put: Option<Sender<Put>>,
    seat: Arc<Seat>,
    thread: Option<JoinHandle<()>>,
}

impl Listening {
    /// The thread waits for the server, so it is told through that.
    fn wake(&self) {
        let (window, kind) = (self.seat.window, self.seat.atoms.OUTPOST_WAKE);
        let event = ClientMessageEvent::new(32, window, kind, [0; 5]);
        let server = &self.seat.server;
        let _ = server.send_event(false, window, EventMask::NO_EVENT, event);
        let _ = server.flush();
    }
}

impl Clipboard for Listening {
    fn put(&self, what: Put) {
        if let Some(put) = &self.put {
            let _ = put.send(what);
            self.wake();
        }
    }

    fn read(&self) -> Result<Option<Copied>, Error> {
        now()
    }
}

impl Drop for Listening {
    fn drop(&mut self) {
        self.put = None;
        self.wake();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// A program that fetches what was put there, in parts.
struct Fetching {
    window: Window,
    property: Atom,
    form: Atom,
    data: Arc<Vec<u8>>,
    given: usize,
}

struct Keeper {
    seat: Arc<Seat>,
    puts: Receiver<Put>,
    hear: Hear,
    asking: Asking,
    /// What was put there, for as long as nobody has copied anything since.
    has: Option<(Form, Arc<Vec<u8>>)>,
    since: Timestamp,
    /// What is there, by whomever, to tell it from something else.
    known: Option<u64>,
    fetching: Vec<Fetching>,
}

fn known(data: &[u8]) -> Option<u64> {
    let mut hasher = DefaultHasher::new();
    data.hash(&mut hasher);
    Some(hasher.finish())
}

impl Keeper {
    fn run(&mut self) -> Result<(), ReplyOrIdError> {
        loop {
            let said = match self.seat.server.wait_for_event()? {
                Event::ClientMessage(e) if e.type_ == self.seat.atoms.OUTPOST_WAKE => {
                    if !self.wake()? {
                        return Ok(());
                    }
                    None
                }
                Event::XfixesSelectionNotify(e) => {
                    if e.owner != self.seat.window && e.owner != x11rb::NONE {
                        (self.has, self.known) = (None, None);
                        self.asking.begin(&self.seat, e.selection_timestamp)?;
                    } else if e.owner == self.seat.window {
                        self.since = e.selection_timestamp;
                    }
                    None
                }
                Event::SelectionNotify(e) => self.asking.answered(&self.seat, &e)?,
                Event::PropertyNotify(e) => {
                    self.more(&e)?;
                    self.asking.part(&self.seat, &e)?
                }
                Event::SelectionRequest(e) => {
                    self.give(&e)?;
                    None
                }
                Event::DestroyNotify(e) => {
                    self.fetching.retain(|f| f.window != e.window);
                    None
                }
                // The window of a program that asked is gone.
                _ => None,
            };
            if let Some(Some(copied)) = said {
                self.known = match &copied {
                    Copied::Text(text) => known(text.as_bytes()),
                    Copied::Picture(png) => known(png),
                    _ => None,
                };
                (self.hear)(copied);
            }
        }
    }

    /// Puts what is to be put; false at the end.
    fn wake(&mut self) -> Result<bool, ReplyOrIdError> {
        loop {
            let put = match self.puts.try_recv() {
                Ok(put) => put,
                Err(mpsc::TryRecvError::Empty) => return Ok(true),
                Err(mpsc::TryRecvError::Disconnected) => return Ok(false),
            };
            let (form, data) = match put {
                Put::Text(text) => (Form::Text, text.replace("\r\n", "\n").into_bytes()),
                Put::Picture(png) => (Form::Picture, png),
            };
            // The same again would go around forever between two that listen.
            let same = known(&data);
            if same == self.known {
                continue;
            }
            self.known = same;
            self.has = Some((form, Arc::new(data)));
            // Whatever is being fetched is not what is there any more.
            self.asking = Asking::default();
            let (window, clipboard) = (self.seat.window, self.seat.atoms.CLIPBOARD);
            self.seat
                .server
                .set_selection_owner(window, clipboard, x11rb::CURRENT_TIME)?;
            self.seat.server.flush()?;
        }
    }

    /// Somebody pastes what was put there.
    fn give(&mut self, asked: &SelectionRequestEvent) -> Result<(), ReplyOrIdError> {
        // Older programs leave it out.
        let property = match asked.property {
            x11rb::NONE => asked.target,
            property => property,
        };
        let done = self.write(asked, property)?;
        let answer = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: asked.time,
            requestor: asked.requestor,
            selection: asked.selection,
            target: asked.target,
            property: if done { property } else { x11rb::NONE },
        };
        let server = &self.seat.server;
        server.send_event(false, asked.requestor, EventMask::NO_EVENT, answer)?;
        server.flush()?;
        Ok(())
    }

    fn write(
        &mut self,
        asked: &SelectionRequestEvent,
        property: Atom,
    ) -> Result<bool, ReplyOrIdError> {
        let (server, atoms) = (&self.seat.server, &self.seat.atoms);
        let Some((form, data)) = &self.has else {
            return Ok(false);
        };
        let forms = match form {
            Form::Picture => vec![atoms.PNG],
            _ => vec![
                atoms.UTF8_STRING,
                atoms.PLAIN_UTF8,
                atoms.PLAIN,
                atoms.TEXT,
                AtomEnum::STRING.into(),
            ],
        };
        let (to, target) = (asked.requestor, asked.target);
        if target == atoms.TARGETS {
            let all = [&[atoms.TARGETS, atoms.TIMESTAMP], &forms[..]].concat();
            server.change_property32(PropMode::REPLACE, to, property, AtomEnum::ATOM, &all)?;
        } else if target == atoms.TIMESTAMP {
            let since = [self.since];
            server.change_property32(PropMode::REPLACE, to, property, AtomEnum::INTEGER, &since)?;
        } else if !forms.contains(&target) {
            return Ok(false);
        } else {
            // It has no other name for what it is.
            let form = if target == atoms.TEXT {
                atoms.UTF8_STRING
            } else {
                target
            };
            let most = PART.min(server.maximum_request_bytes() / 2);
            if data.len() <= most {
                server.change_property8(PropMode::REPLACE, to, property, form, data)?;
                return Ok(true);
            }
            if self.fetching.len() == FETCHING {
                self.fetching.remove(0);
            }
            self.fetching.push(Fetching {
                window: to,
                property,
                form,
                data: data.clone(),
                given: 0,
            });
            let events = EventMask::PROPERTY_CHANGE | EventMask::STRUCTURE_NOTIFY;
            let about = ChangeWindowAttributesAux::new().event_mask(events);
            server.change_window_attributes(to, &about)?;
            let size = [u32::try_from(data.len()).unwrap_or(u32::MAX)];
            server.change_property32(PropMode::REPLACE, to, property, atoms.INCR, &size)?;
        }
        Ok(true)
    }

    /// The next part, once the one before was taken; nothing means the end.
    fn more(&mut self, event: &PropertyNotifyEvent) -> Result<(), ReplyOrIdError> {
        let taken = event.state == Property::DELETE;
        let is = |f: &Fetching| f.window == event.window && f.property == event.atom;
        let Some(i) = self.fetching.iter().position(is).filter(|_| taken) else {
            return Ok(());
        };
        let server = &self.seat.server;
        let most = PART.min(server.maximum_request_bytes() / 2);
        let to = &mut self.fetching[i];
        let part = &to.data[to.given..to.data.len().min(to.given + most)];
        server.change_property8(PropMode::REPLACE, to.window, to.property, to.form, part)?;
        server.flush()?;
        to.given += part.len();
        if part.is_empty() {
            self.fetching.remove(i);
        }
        Ok(())
    }
}
