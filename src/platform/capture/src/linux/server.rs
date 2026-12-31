// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What an X server says about its screens and windows.

use std::{env, fs};

use x11rb::{
    connection::{Connection, RequestConnection},
    errors::ReplyError,
    protocol::{
        randr::{self, ConnectionExt as _},
        xproto::{AtomEnum, ConnectionExt as _, GetPropertyReply, ImageOrder, Window},
    },
    rust_connection::RustConnection,
};

use crate::{Display, Error, Offer, Shared, tell_apart};

/// Something was not to be had, but may be later: a window or a screen that
/// just went or changed.
pub fn lost(e: impl std::fmt::Display) -> Error {
    Error::Lost(format!("the X server: {e}"))
}

pub fn failed(e: impl std::fmt::Display) -> Error {
    Error::Failed(format!("the X server: {e}"))
}

pub struct Server {
    pub connection: RustConnection,
    pub root: Window,
    screen: usize,
}

impl Server {
    pub fn open() -> Result<Self, Error> {
        let (connection, screen) = x11rb::connect(None).map_err(lost)?;
        let root = connection.setup().roots[screen].root;
        Ok(Self {
            connection,
            root,
            screen,
        })
    }

    /// Whether its pixels are as [`crate::Bitmap`] has them. All that people
    /// still use are.
    pub fn has_our_pixels(&self) -> Result<(), Error> {
        let setup = self.connection.setup();
        let screen = &setup.roots[self.screen];
        let format = setup
            .pixmap_formats
            .iter()
            .find(|f| f.depth == screen.root_depth);
        let mut visuals = screen.allowed_depths.iter().flat_map(|d| &d.visuals);
        let visual = visuals.find(|v| v.visual_id == screen.root_visual);
        let ours = setup.image_byte_order == ImageOrder::LSB_FIRST
            && format.is_some_and(|f| f.bits_per_pixel == 32)
            && visual.is_some_and(|v| {
                (v.red_mask, v.green_mask, v.blue_mask) == (0xff_0000, 0xff00, 0xff)
            });
        if ours {
            Ok(())
        } else {
            Err(Error::Failed(format!(
                "the screen has a color depth of {}, which is not supported",
                screen.root_depth
            )))
        }
    }

    /// Of the screen and of windows on it that ask for nothing else.
    pub fn depth(&self) -> u8 {
        self.connection.setup().roots[self.screen].root_depth
    }

    fn monitors(&self) -> Result<Vec<Display>, ReplyError> {
        let connection = &self.connection;
        if connection
            .extension_information(randr::X11_EXTENSION_NAME)?
            .is_none()
        {
            return Ok(Vec::new());
        }
        // It has to hear which version we mean before anything else.
        let version = connection.randr_query_version(1, 5)?.reply()?;
        if (version.major_version, version.minor_version) < (1, 5) {
            return Ok(Vec::new());
        }
        let all = connection.randr_get_monitors(self.root, true)?.reply()?;
        let mut displays = Vec::new();
        for m in all.monitors {
            let name = connection.get_atom_name(m.name)?.reply()?.name;
            displays.push(Display {
                id: 0,
                name: String::from_utf8_lossy(&name).into_owned(),
                x: m.x.into(),
                y: m.y.into(),
                width: m.width.into(),
                height: m.height.into(),
                primary: m.primary,
            });
        }
        displays.retain(|d| d.width > 0 && d.height > 0);
        Ok(displays)
    }

    /// From left to right.
    pub fn displays(&self) -> Result<Vec<Display>, Error> {
        let mut displays = self.monitors().map_err(lost)?;
        if displays.is_empty() {
            let all = self.connection.get_geometry(self.root).map_err(lost)?;
            let all = all.reply().map_err(lost)?;
            displays.push(Display {
                id: 0,
                name: "Screen".into(),
                x: 0,
                y: 0,
                width: all.width.into(),
                height: all.height.into(),
                primary: true,
            });
        }
        displays.sort_by_key(|d| (d.x, d.y));
        // Nobody has to have chosen one.
        if !displays.iter().any(|d| d.primary) {
            displays[0].primary = true;
        }
        let names: Vec<String> = displays.iter().map(|d| d.name.clone()).collect();
        tell_apart(&mut displays, &names);
        Ok(displays)
    }

    /// 0 is the primary one.
    pub fn display(&self, id: u32) -> Result<Display, Error> {
        let mut all = self.displays()?.into_iter();
        all.find(|d| d.id == id || id == 0 && d.primary)
            .ok_or_else(|| Error::Lost("there is no such display any more".into()))
    }

    fn atom(&self, name: &str) -> Option<u32> {
        let atom = self.connection.intern_atom(false, name.as_bytes()).ok()?;
        Some(atom.reply().ok()?.atom)
    }

    fn property(&self, of: Window, name: &str) -> Option<GetPropertyReply> {
        let name = self.atom(name)?;
        let any = AtomEnum::ANY;
        let asked = self
            .connection
            .get_property(false, of, name, any, 0, 1 << 16);
        asked.ok()?.reply().ok()
    }

    fn numbers(&self, of: Window, name: &str) -> Vec<u32> {
        let found = self.property(of, name);
        let all = found.as_ref().and_then(|p| p.value32());
        all.into_iter().flatten().collect()
    }

    /// A window's title, if people see the window and would know it by that.
    fn title(&self, window: Window) -> Option<String> {
        let is = |property: &str, value: &str| {
            let value = self.atom(value);
            value.is_some_and(|v| self.numbers(window, property).contains(&v))
        };
        if is("_NET_WM_STATE", "_NET_WM_STATE_HIDDEN")
            || is("_NET_WM_WINDOW_TYPE", "_NET_WM_WINDOW_TYPE_DESKTOP")
            || is("_NET_WM_WINDOW_TYPE", "_NET_WM_WINDOW_TYPE_DOCK")
        {
            return None;
        }
        ["_NET_WM_NAME", "WM_NAME"].iter().find_map(|name| {
            let text = self.property(window, name)?.value;
            let text = String::from_utf8_lossy(&text).trim().to_owned();
            (!text.is_empty()).then_some(text)
        })
    }

    /// The windows from front to back, without those of this very program.
    pub fn windows(&self) -> Vec<Offer> {
        let ours = env::current_exe().ok();
        let is_ours = |window: Window| {
            let process = self.numbers(window, "_NET_WM_PID");
            let program = process
                .first()
                .and_then(|p| fs::read_link(format!("/proc/{p}/exe")).ok());
            program.is_some() && program == ours
        };
        let all = self.numbers(self.root, "_NET_CLIENT_LIST_STACKING");
        all.into_iter()
            .rev()
            .filter(|w| !is_ours(*w))
            .filter_map(|w| {
                Some(Offer {
                    what: Shared::Window(isize::try_from(w).ok()?),
                    name: self.title(w)?,
                })
            })
            .collect()
    }
}
