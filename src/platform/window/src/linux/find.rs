// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Where windows and the pointer are. Those of another program are for tests
//! that use one by hand.

use x11rb::{
    connection::Connection,
    protocol::xproto::{
        AtomEnum, ClientMessageEvent, ConnectionExt, EventMask, GetPropertyReply, Window,
    },
    rust_connection::RustConnection,
};

/// Where the pointer is in this window's content, in pixels. `None` with
/// Wayland, where that comes with the files.
pub fn pointer_in(window: isize) -> Option<(i32, i32)> {
    let window = u32::try_from(window).ok()?;
    let (server, _) = x11rb::connect(None).ok()?;
    let at = server.query_pointer(window).ok()?.reply().ok()?;
    Some((at.win_x.into(), at.win_y.into()))
}

/// A window as people see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    handle: u32,
    pub title: String,
    pub class: String,
    pub process: u32,
    /// Its content, in pixels of the desktop.
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    /// It has the keyboard.
    pub in_front: bool,
}

/// What a desktop says about its windows, on an X server.
struct Desk {
    server: RustConnection,
    root: Window,
}

impl Desk {
    fn new() -> Option<Self> {
        let (server, screen) = x11rb::connect(None).ok()?;
        let root = server.setup().roots[screen].root;
        Some(Self { server, root })
    }

    fn atom(&self, name: &str) -> Option<u32> {
        let atom = self.server.intern_atom(false, name.as_bytes()).ok()?;
        Some(atom.reply().ok()?.atom)
    }

    fn property(&self, of: Window, name: &str) -> Option<GetPropertyReply> {
        let name = self.atom(name)?;
        let asked = self
            .server
            .get_property(false, of, name, AtomEnum::ANY, 0, 1 << 16);
        asked.ok()?.reply().ok()
    }

    fn numbers(&self, of: Window, name: &str) -> Vec<u32> {
        let found = self.property(of, name);
        let all = found.as_ref().and_then(|p| p.value32());
        all.into_iter().flatten().collect()
    }

    fn text(&self, of: Window, name: &str) -> String {
        let found = self.property(of, name).map(|p| p.value);
        String::from_utf8_lossy(&found.unwrap_or_default()).into_owned()
    }

    fn front(&self) -> Option<Window> {
        let front = self.numbers(self.root, "_NET_ACTIVE_WINDOW");
        front.first().copied().filter(|w| *w != 0)
    }

    fn about(&self, window: Window) -> Option<Found> {
        let size = self.server.get_geometry(window).ok()?.reply().ok()?;
        let at = self
            .server
            .translate_coordinates(window, self.root, 0, 0)
            .ok()?
            .reply()
            .ok()?;
        let class = self.text(window, "WM_CLASS");
        Some(Found {
            handle: window,
            title: self.text(window, "_NET_WM_NAME"),
            class: class.split('\0').nth(1).unwrap_or_default().to_owned(),
            process: *self.numbers(window, "_NET_WM_PID").first()?,
            x: at.dst_x.into(),
            y: at.dst_y.into(),
            width: size.width.into(),
            height: size.height.into(),
            in_front: self.front() == Some(window),
        })
    }

    /// Asks whoever manages the windows.
    fn ask(&self, window: Window, name: &str, data: [u32; 5]) -> Option<()> {
        let message = ClientMessageEvent::new(32, window, self.atom(name)?, data);
        let to = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
        let sent = self.server.send_event(false, self.root, to, message).ok()?;
        sent.check().ok()
    }
}

/// The windows of a process, the topmost first. For tests that use a program by
/// hand, on an X server.
pub fn windows_of(process: u32) -> Vec<Found> {
    let Some(desk) = Desk::new() else {
        return Vec::new();
    };
    let all = desk.numbers(desk.root, "_NET_CLIENT_LIST_STACKING");
    let all = all.into_iter().rev().filter_map(|w| desk.about(w));
    all.filter(|w| w.process == process).collect()
}

/// The one that has the keyboard, whosever it is.
pub fn in_front() -> Option<Found> {
    let desk = Desk::new()?;
    desk.about(desk.front()?)
}

impl Found {
    /// Puts it before all others for good, and there if a place is given: from
    /// the left, from the top, wide and high.
    pub fn put(&self, place: Option<(i32, i32, i32, i32)>) -> bool {
        let put = || {
            let desk = Desk::new()?;
            let above = desk.atom("_NET_WM_STATE_ABOVE")?;
            desk.ask(self.handle, "_NET_WM_STATE", [1, above, 0, 1, 0])?;
            if let Some((x, y, width, height)) = place {
                // From its corner, with all four, asked for by a program.
                let [x, y, width, height] = [x, y, width, height].map(i32::cast_unsigned);
                let what = [1 | 0xf << 8 | 1 << 12, x, y, width, height];
                desk.ask(self.handle, "_NET_MOVERESIZE_WINDOW", what)?;
            }
            Some(())
        };
        put().is_some()
    }
}
