// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The keys that a desktop keeps for itself, such as Alt+Tab. All others come
//! to a window anyway; these do once it has been asked for them, in the way
//! each kind of desktop has for that.

#![allow(unsafe_code)]

use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    ptr::NonNull,
    time::{Duration, Instant},
};

use raw_window_handle::RawDisplayHandle;
use wayland_backend::client::{Backend, ObjectId};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_registry::WlRegistry, wl_seat::WlSeat, wl_surface::WlSurface},
};
use wayland_protocols::wp::keyboard_shortcuts_inhibit::zv1::client::{
    zwp_keyboard_shortcuts_inhibit_manager_v1::ZwpKeyboardShortcutsInhibitManagerV1 as Manager,
    zwp_keyboard_shortcuts_inhibitor_v1::{self, ZwpKeyboardShortcutsInhibitorV1 as Inhibitor},
};
use x11_dl::xlib;

use crate::{Display, Error, Pressed};

/// Another program may have the keyboard for a moment, as an open menu does.
const AGAIN: Duration = Duration::from_millis(250);
const KEEPS: &str = "This desktop keeps its own keys, such as Alt+Tab.";

/// The desktop's own keys, for one window, while they are taken.
pub struct Keyboard {
    kind: Kind,
    /// The last to go.
    _display: Display,
}

enum Kind {
    X11(Box<X11>),
    Wayland(Box<Wayland>),
}

impl Keyboard {
    /// `window` is its handle. All other keys come to it as they do to any, so
    /// nothing is told here.
    pub fn new(
        display: Display,
        window: isize,
        _tell: impl Fn(Pressed) + Send + 'static,
    ) -> Result<Self, Error> {
        let what = |e: &dyn std::fmt::Display| Error(format!("the desktop: {e}"));
        let kind = match display.display_handle().map_err(|e| what(&e))?.as_raw() {
            RawDisplayHandle::Xlib(on) => {
                let on = on.display.ok_or(Error("there is no display".into()))?;
                let window = xlib::Window::try_from(window).map_err(|e| what(&e))?;
                Kind::X11(Box::new(X11::new(on, window)?))
            }
            RawDisplayHandle::Wayland(on) => {
                let surface = NonNull::new(window as *mut c_void);
                let surface = surface.ok_or(Error("there is no window".into()))?;
                Kind::Wayland(Box::new(Wayland::new(on.display, surface)?))
            }
            _ => return Err(Error("this kind of desktop is not known".into())),
        };
        Ok(Self {
            kind,
            _display: display,
        })
    }

    /// It is asked for keys once, and needs nothing to go on.
    pub fn is_deaf(&self) -> bool {
        false
    }

    /// Takes them, or gives them back. Only for the window in front.
    pub fn take(&self, taken: bool) {
        match &self.kind {
            Kind::X11(x11) => x11.take(taken),
            Kind::Wayland(wayland) => wayland.take(taken),
        }
    }

    /// Whether they were asked for, and not given back since.
    pub fn taken(&self) -> bool {
        match &self.kind {
            Kind::X11(x11) => x11.taken.get(),
            Kind::Wayland(wayland) => wayland.taken.get(),
        }
    }

    /// Why the desktop keeps them although they are taken.
    pub fn kept(&self) -> Option<&'static str> {
        match &self.kind {
            Kind::X11(_) => None,
            Kind::Wayland(wayland) => wayland.kept(),
        }
    }
}

/// X11 gives one window every key. It has to be asked over the window's own
/// connection, or the keys would go to another.
struct X11 {
    xlib: xlib::Xlib,
    display: NonNull<c_void>,
    window: xlib::Window,
    taken: Cell<bool>,
    tried: Cell<Option<Instant>>,
}

impl X11 {
    fn new(display: NonNull<c_void>, window: xlib::Window) -> Result<Self, Error> {
        Ok(Self {
            xlib: xlib::Xlib::open().map_err(|e| Error(format!("the display: {e}")))?,
            display,
            window,
            taken: Cell::new(false),
            tried: Cell::new(None),
        })
    }

    fn take(&self, taken: bool) {
        if taken == self.taken.get() {
            return;
        }
        let display = self.display.as_ptr().cast();
        if !taken {
            // SAFETY: the window's display, which is open for longer than this.
            unsafe {
                (self.xlib.XUngrabKeyboard)(display, xlib::CurrentTime);
                (self.xlib.XFlush)(display);
            }
            self.taken.set(false);
            self.tried.set(None);
            return;
        }
        if self.tried.get().is_some_and(|at| at.elapsed() < AGAIN) {
            return;
        }
        self.tried.set(Some(Instant::now()));
        // SAFETY: as above, and the window is one of that display.
        let done = unsafe {
            (self.xlib.XGrabKeyboard)(
                display,
                self.window,
                xlib::True,
                xlib::GrabModeAsync,
                xlib::GrabModeAsync,
                xlib::CurrentTime,
            )
        };
        self.taken.set(done == xlib::GrabSuccess);
        if done != xlib::GrabSuccess {
            tracing::debug!(done, "another program has the keyboard");
        }
    }
}

impl Drop for X11 {
    fn drop(&mut self) {
        self.take(false);
    }
}

/// With Wayland the compositor decides, and may ask whoever sits there first.
struct Wayland {
    connection: Connection,
    queue: RefCell<EventQueue<Heard>>,
    heard: RefCell<Heard>,
    surface: WlSurface,
    seat: WlSeat,
    /// `None`: it does not let anybody have them.
    manager: Option<Manager>,
    asked: RefCell<Option<Inhibitor>>,
    /// Wanted, whether or not there is somebody to ask.
    taken: Cell<bool>,
}

#[derive(Default)]
struct Heard {
    /// What the compositor has said to it.
    active: Option<bool>,
}

impl Wayland {
    /// The display is live for longer than this; the window is its handle.
    fn new(display: NonNull<c_void>, surface: NonNull<c_void>) -> Result<Self, Error> {
        let what = |e: &dyn std::fmt::Display| Error(format!("the desktop: {e}"));
        // SAFETY: a live `wl_display`, which `Keyboard` keeps until after this.
        let backend = unsafe { Backend::from_foreign_display(display.as_ptr().cast()) };
        let connection = Connection::from_backend(backend);
        let (globals, queue) = registry_queue_init::<Heard>(&connection).map_err(|e| what(&e))?;
        let hear = queue.handle();
        let seat = globals.bind(&hear, 1..=5, ()).map_err(|e| what(&e))?;
        let manager = globals.bind(&hear, 1..=1, ()).ok();
        // SAFETY: what a window's handle is with Wayland: its live surface.
        let id = unsafe { ObjectId::from_ptr(WlSurface::interface(), surface.as_ptr().cast()) };
        let surface = id.map_err(|e| what(&e))?;
        let surface = WlSurface::from_id(&connection, surface).map_err(|e| what(&e))?;
        Ok(Self {
            connection,
            queue: RefCell::new(queue),
            heard: RefCell::default(),
            surface,
            seat,
            manager,
            asked: RefCell::default(),
            taken: Cell::new(false),
        })
    }

    fn take(&self, taken: bool) {
        if self.taken.replace(taken) == taken {
            return;
        }
        let mut asked = self.asked.borrow_mut();
        if let Some(inhibitor) = asked.take() {
            inhibitor.destroy();
        } else if let Some(manager) = &self.manager {
            let hear = self.queue.borrow().handle();
            *asked = Some(manager.inhibit_shortcuts(&self.surface, &self.seat, &hear, ()));
        }
        self.heard.borrow_mut().active = None;
        let _ = self.connection.flush();
    }

    fn kept(&self) -> Option<&'static str> {
        if self.manager.is_none() {
            return Some(KEEPS);
        }
        // The window's own loop reads what comes, and leaves this to us.
        let mut heard = self.heard.borrow_mut();
        let _ = self.queue.borrow_mut().dispatch_pending(&mut heard);
        (heard.active == Some(false)).then_some(KEEPS)
    }
}

impl Drop for Wayland {
    fn drop(&mut self) {
        self.take(false);
        if let Some(manager) = &self.manager {
            manager.destroy();
        }
        let _ = self.connection.flush();
    }
}

impl Dispatch<Inhibitor, ()> for Heard {
    fn event(
        heard: &mut Self,
        _: &Inhibitor,
        event: zwp_keyboard_shortcuts_inhibitor_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_keyboard_shortcuts_inhibitor_v1::Event::Active => heard.active = Some(true),
            zwp_keyboard_shortcuts_inhibitor_v1::Event::Inactive => heard.active = Some(false),
            _ => {}
        }
    }
}

/// Nothing is wanted of what these say.
macro_rules! quiet {
    ($($what:ty, $with:ty;)*) => {$(
        impl Dispatch<$what, $with> for Heard {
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
    WlSurface, ();
    Manager, ();
}
