// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The clipboard of a Wayland desktop, and files dropped onto a window there:
//! both are told to a program's windows, while they have the keyboard or the
//! pointer, and to nobody else.

use std::{
    hash::{DefaultHasher, Hash, Hasher},
    io::{Read, Write},
    os::fd::AsFd,
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender, TryRecvError},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use raw_window_handle::RawDisplayHandle;
use wayland_backend::client::Backend;
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, event_created_child,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_callback::WlCallback,
        wl_data_device::{self, WlDataDevice},
        wl_data_device_manager::{DndAction, WlDataDeviceManager},
        wl_data_offer::{self, WlDataOffer},
        wl_data_source::{self, WlDataSource},
        wl_keyboard::{self, WlKeyboard},
        wl_pointer::{self, WlPointer},
        wl_registry::WlRegistry,
        wl_seat::WlSeat,
    },
};

use super::{
    super::{Clipboard, Copied, Display, Dropped, Fell, Hear, MOST, MOST_PICTURE, Put},
    files,
};
use crate::Error;

const TEXTS: [&str; 5] = [
    "text/plain;charset=utf-8",
    "UTF8_STRING",
    "text/plain",
    "TEXT",
    "STRING",
];
const PNG: &str = "image/png";
const FILES: &str = "text/uri-list";
/// What we put there ourselves has this as well.
const OURS: &str = "application/x-outpost-viewer";
/// Password managers say so that nobody is to keep it.
const SECRET: &str = "x-kde-passwordManagerHint";
/// How long a program has to say what it copied, when somebody waits for it.
const PATIENCE: Duration = Duration::from_secs(2);

enum Ask {
    /// Nobody uses it any more.
    End,
    Put(Put),
    Text(Sender<Option<Copied>>),
    /// A copy that was read; and whether it is new to whoever listens.
    Read(Copied, bool),
}

/// Listens for the windows of this display.
#[allow(unsafe_code)]
pub fn open(display: Display, hear: Hear, fell: Fell) -> Result<Box<dyn Clipboard>, Error> {
    let what = |e: &dyn std::fmt::Display| Error(format!("the clipboard: {e}"));
    let handle = display.display_handle().map_err(|e| what(&e))?.as_raw();
    let RawDisplayHandle::Wayland(handle) = handle else {
        return Err(Error("the clipboard: another kind of desktop".into()));
    };
    // SAFETY: a live `wl_display` for as long as `display` is there, which is
    // kept until the thread that uses this is over.
    let backend = unsafe { Backend::from_foreign_display(handle.display.as_ptr().cast()) };
    let connection = Connection::from_backend(backend);
    let (globals, queue) = registry_queue_init::<Desk>(&connection).map_err(|e| what(&e))?;
    let on = queue.handle();
    let seat: WlSeat = globals.bind(&on, 1..=5, ()).map_err(|e| what(&e))?;
    let manager: WlDataDeviceManager = globals.bind(&on, 1..=3, ()).map_err(|e| what(&e))?;
    let device = manager.get_data_device(&seat, &on, ());
    let _keyboard = seat.get_keyboard(&on, ());
    let _pointer = seat.get_pointer(&on, ());
    let (ask, asks) = mpsc::channel();
    let desk = Desk {
        manager,
        device,
        asks,
        ask: ask.clone(),
        connection: connection.clone(),
        on: on.clone(),
        hear,
        fell: Arc::new(std::sync::Mutex::new(fell)),
        serial: 0,
        focused: false,
        waiting: None,
        source: None,
        offered: Vec::new(),
        there: None,
        first: true,
        told: None,
        dragged: None,
        over: false,
    };
    let wake = Wake { connection, on };
    let thread = thread::spawn(move || run(queue, desk));
    wake.wake();
    Ok(Box::new(Listening {
        ask,
        wake,
        thread: Some(thread),
        _display: display,
    }))
}

fn run(mut queue: EventQueue<Desk>, mut desk: Desk) {
    while !desk.over {
        if let Err(e) = queue.blocking_dispatch(&mut desk) {
            tracing::warn!(error = %e, "the clipboard is not shared any more");
            return;
        }
        desk.asked();
    }
    desk.device.release();
    let _ = desk.connection.flush();
}

/// The thread waits for the compositor, so it is told through that: an answer
/// to nothing.
#[derive(Clone)]
struct Wake {
    connection: Connection,
    on: QueueHandle<Desk>,
}

impl Wake {
    fn wake(&self) {
        self.connection.display().sync(&self.on, ());
        let _ = self.connection.flush();
    }
}

struct Listening {
    ask: Sender<Ask>,
    wake: Wake,
    thread: Option<JoinHandle<()>>,
    /// The last to go.
    _display: Display,
}

impl Clipboard for Listening {
    fn put(&self, what: Put) {
        let _ = self.ask.send(Ask::Put(what));
        self.wake.wake();
    }

    fn read(&self) -> Result<Option<Copied>, Error> {
        let (say, said) = mpsc::channel();
        let _ = self.ask.send(Ask::Text(say));
        self.wake.wake();
        said.recv_timeout(PATIENCE)
            .map_err(|_| Error("whoever copied something does not say what".into()))
    }
}

impl Drop for Listening {
    fn drop(&mut self) {
        let _ = self.ask.send(Ask::End);
        self.wake.wake();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Desk {
    manager: WlDataDeviceManager,
    device: WlDataDevice,
    asks: Receiver<Ask>,
    /// For what was read meanwhile.
    ask: Sender<Ask>,
    connection: Connection,
    on: QueueHandle<Self>,
    hear: Hear,
    fell: Arc<std::sync::Mutex<Fell>>,
    /// Of what somebody did last in one of the windows: only then may a program
    /// put something on the clipboard.
    serial: u32,
    focused: bool,
    /// To be put there once a window has the keyboard.
    waiting: Option<Put>,
    source: Option<(WlDataSource, Arc<Vec<u8>>)>,
    /// What each offer has, until it is one of those below.
    offered: Vec<(WlDataOffer, Vec<String>)>,
    /// What is on the clipboard.
    there: Option<(WlDataOffer, Vec<String>)>,
    /// What was there before is not told.
    first: bool,
    /// It is offered anew whenever a window is entered.
    told: Option<u64>,
    dragged: Option<(WlDataOffer, isize, f64, f64)>,
    over: bool,
}

impl Desk {
    /// Does what was asked for since.
    fn asked(&mut self) {
        loop {
            match self.asks.try_recv() {
                Ok(Ask::Put(put)) => {
                    self.waiting = Some(put);
                    self.put();
                }
                Ok(Ask::Text(say)) => {
                    let has = |t: &&&str| {
                        let there = self.there.as_ref();
                        there.is_some_and(|(_, has)| has.iter().any(|h| h == **t))
                    };
                    let Some(form) = TEXTS.iter().find(has) else {
                        let _ = say.send(None);
                        continue;
                    };
                    self.read(form, move |data| {
                        let _ = say.send(text(data));
                    });
                }
                Ok(Ask::Read(copied, new)) => {
                    let mut hasher = DefaultHasher::new();
                    match &copied {
                        Copied::Text(text) => text.hash(&mut hasher),
                        Copied::Picture(png) => png.hash(&mut hasher),
                        _ => {}
                    }
                    let told = Some(hasher.finish());
                    if new && told != self.told {
                        (self.hear)(copied);
                    }
                    self.told = told;
                }
                Err(TryRecvError::Empty) => return,
                Ok(Ask::End) | Err(TryRecvError::Disconnected) => {
                    self.over = true;
                    return;
                }
            }
        }
    }

    fn put(&mut self) {
        if !self.focused {
            return;
        }
        let Some(put) = self.waiting.take() else {
            return;
        };
        let (forms, data): (&[&str], _) = match put {
            Put::Text(text) => (&TEXTS, text.replace("\r\n", "\n").into_bytes()),
            Put::Picture(png) => (&[PNG], png),
        };
        let source = self.manager.create_data_source(&self.on, ());
        for form in forms.iter().chain([&OURS]) {
            source.offer((*form).to_owned());
        }
        self.device.set_selection(Some(&source), self.serial);
        if let Some((before, _)) = self.source.replace((source, Arc::new(data))) {
            before.destroy();
        }
        let _ = self.connection.flush();
    }

    /// Has whoever copied something write it in this form, and reads that.
    fn read(&self, form: &str, then: impl FnOnce(Vec<u8>) + Send + 'static) {
        if let Some((offer, _)) = &self.there {
            read(offer, form, &self.connection, then);
        }
    }

    fn selected(&mut self, offer: Option<WlDataOffer>) {
        let first = std::mem::take(&mut self.first);
        let there = offer.and_then(|offer| self.taken(&offer).map(|has| (offer, has)));
        if let Some((before, _)) = std::mem::replace(&mut self.there, there) {
            before.destroy();
        }
        let Some((_, has)) = &self.there else { return };
        let has = |form: &str| has.iter().any(|h| h == form);
        if has(OURS) || has(SECRET) {
            return;
        }
        let (tell, wake) = (
            self.ask.clone(),
            Wake {
                connection: self.connection.clone(),
                on: self.on.clone(),
            },
        );
        let said = move |copied: Option<Copied>| {
            if let Some(copied) = copied {
                let _ = tell.send(Ask::Read(copied, !first));
                wake.wake();
            }
        };
        if let Some(form) = TEXTS.iter().find(|t| has(t)) {
            self.read(form, move |data| said(text(data)));
        } else if has(PNG) {
            self.read(PNG, move |data| {
                said(if data.len() > MOST_PICTURE {
                    Some(Copied::PictureTooLarge)
                } else {
                    Some(Copied::Picture(data)).filter(|c| *c != Copied::Picture(Vec::new()))
                });
            });
        }
    }

    fn taken(&mut self, offer: &WlDataOffer) -> Option<Vec<String>> {
        let i = self.offered.iter().position(|(o, _)| o == offer)?;
        Some(self.offered.remove(i).1)
    }

    /// Files were let go of over one of the windows.
    fn fell(&mut self) {
        let Some((offer, window, x, y)) = self.dragged.take() else {
            return;
        };
        let (fell, connection) = (self.fell.clone(), self.connection.clone());
        let done = offer.clone();
        read(&offer, FILES, &self.connection, move |data| {
            if done.version() >= 3 {
                done.finish();
            }
            done.destroy();
            let _ = connection.flush();
            let files = files(&data);
            if !files.is_empty() {
                let fell = fell.lock().unwrap_or_else(|p| p.into_inner());
                fell(Dropped {
                    window,
                    x,
                    y,
                    files,
                });
            }
        });
    }
}

fn text(data: Vec<u8>) -> Option<Copied> {
    if data.len() > MOST {
        return Some(Copied::TooLarge);
    }
    let text = String::from_utf8(data).ok()?;
    (!text.is_empty()).then_some(Copied::Text(text))
}

/// On a thread of its own: the other program takes as long as it does.
fn read(
    offer: &WlDataOffer,
    form: &str,
    connection: &Connection,
    then: impl FnOnce(Vec<u8>) + Send + 'static,
) {
    let (from, to) = match std::io::pipe() {
        Ok(pipe) => pipe,
        Err(e) => return tracing::warn!(error = %e, "the clipboard cannot be read"),
    };
    offer.receive(form.to_owned(), to.as_fd());
    let _ = connection.flush();
    drop(to);
    thread::spawn(move || {
        let mut data = Vec::new();
        let most = u64::try_from(MOST_PICTURE).unwrap_or(u64::MAX) + 1;
        match from.take(most).read_to_end(&mut data) {
            Ok(_) => then(data),
            Err(e) => tracing::warn!(error = %e, "the clipboard cannot be read"),
        }
    });
}

impl Dispatch<WlDataDevice, ()> for Desk {
    fn event(
        desk: &mut Self,
        _: &WlDataDevice,
        event: wl_data_device::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_device::Event::DataOffer { id } => desk.offered.push((id, Vec::new())),
            wl_data_device::Event::Selection { id } => desk.selected(id),
            wl_data_device::Event::Enter {
                serial,
                surface,
                x,
                y,
                id: Some(offer),
            } => {
                let has = desk.taken(&offer).unwrap_or_default();
                if !has.iter().any(|form| form == FILES) {
                    offer.accept(serial, None);
                    offer.destroy();
                    return;
                }
                offer.accept(serial, Some(FILES.to_owned()));
                if offer.version() >= 3 {
                    offer.set_actions(DndAction::Copy, DndAction::Copy);
                }
                let window = surface.id().as_ptr() as isize;
                desk.dragged = Some((offer, window, x, y));
            }
            wl_data_device::Event::Motion { x, y, .. } => {
                if let Some((_, _, was_x, was_y)) = &mut desk.dragged {
                    (*was_x, *was_y) = (x, y);
                }
            }
            wl_data_device::Event::Leave => {
                if let Some((offer, ..)) = desk.dragged.take() {
                    offer.destroy();
                }
            }
            wl_data_device::Event::Drop => desk.fell(),
            _ => {}
        }
    }

    event_created_child!(Desk, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, ()),
    ]);
}

impl Dispatch<WlDataOffer, ()> for Desk {
    fn event(
        desk: &mut Self,
        offer: &WlDataOffer,
        event: wl_data_offer::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_data_offer::Event::Offer { mime_type } = event
            && let Some((_, has)) = desk.offered.iter_mut().find(|(o, _)| o == offer)
        {
            has.push(mime_type);
        }
    }
}

impl Dispatch<WlDataSource, ()> for Desk {
    fn event(
        desk: &mut Self,
        source: &WlDataSource,
        event: wl_data_source::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some((ours, data)) = &desk.source else {
            return;
        };
        if ours != source {
            return;
        }
        match event {
            wl_data_source::Event::Send { mime_type, fd } if mime_type != OURS => {
                let data = data.clone();
                thread::spawn(move || {
                    // Whoever asked may have changed its mind.
                    let _ = std::fs::File::from(fd).write_all(&data);
                });
            }
            wl_data_source::Event::Cancelled => {
                source.destroy();
                desk.source = None;
            }
            _ => {}
        }
    }
}

impl Dispatch<WlKeyboard, ()> for Desk {
    fn event(
        desk: &mut Self,
        _: &WlKeyboard,
        event: wl_keyboard::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Enter { serial, .. } => {
                (desk.serial, desk.focused) = (serial, true);
                desk.put();
            }
            wl_keyboard::Event::Leave { .. } => desk.focused = false,
            wl_keyboard::Event::Key { serial, .. } => desk.serial = serial,
            _ => {}
        }
    }
}

impl Dispatch<WlPointer, ()> for Desk {
    fn event(
        desk: &mut Self,
        _: &WlPointer,
        event: wl_pointer::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_pointer::Event::Button { serial, .. } = event {
            desk.serial = serial;
        }
    }
}

/// Nothing is wanted of what these say.
macro_rules! quiet {
    ($($what:ty, $with:ty;)*) => {$(
        impl Dispatch<$what, $with> for Desk {
            fn event(
                _: &mut Self,
                _: &$what,
                _: <$what as Proxy>::Event,
                _: &$with,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }
    )*};
}

quiet! {
    WlRegistry, GlobalListContents;
    WlSeat, ();
    WlDataDeviceManager, ();
    WlCallback, ();
}
