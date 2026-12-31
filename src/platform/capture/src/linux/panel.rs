// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The window of a panel, which no window manager has a say in.

use x11rb::{
    COPY_DEPTH_FROM_PARENT, COPY_FROM_PARENT,
    connection::Connection,
    errors::{ReplyError, ReplyOrIdError},
    protocol::{
        Event,
        xproto::{
            AtomEnum, ConfigureWindowAux, ConnectionExt as _, CreateGCAux, CreateWindowAux,
            EventMask, Gcontext, ImageFormat, PropMode, StackMode, WindowClass,
        },
    },
    resource_manager,
    wrapper::ConnectionExt as _,
};

use super::server::{Server, lost};
use crate::{
    Bitmap, Error,
    panel::{Area, Mouse},
};

/// So many rows of a picture at a time: every server takes them.
const ROWS: usize = 32;

pub struct Window {
    server: Server,
    window: u32,
    context: Gcontext,
    picture: Bitmap,
    is_lost: bool,
}

fn short(v: i32) -> i16 {
    i16::try_from(v).unwrap_or(0)
}

fn side(v: i32) -> u16 {
    u16::try_from(v).unwrap_or(1).max(1)
}

/// The monitor at this place, or at the mouse.
fn screen_of(server: &Server, at: Option<(i32, i32)>) -> Result<(Area, f32), Error> {
    let connection = &server.connection;
    let (x, y) = match at {
        Some(at) => at,
        None => {
            let mouse = connection.query_pointer(server.root).map_err(lost)?;
            let mouse = mouse.reply().map_err(lost)?;
            (mouse.root_x.into(), mouse.root_y.into())
        }
    };
    let areas: Vec<Area> = server
        .displays()?
        .iter()
        .map(|d| Area {
            x: d.x,
            y: d.y,
            width: d.width.cast_signed(),
            height: d.height.cast_signed(),
        })
        .collect();
    let far = |a: &Area| {
        let out = |v: i32, low: i32, size: i32| (low - v).max(v - (low + size - 1)).max(0);
        out(x, a.x, a.width).saturating_add(out(y, a.y, a.height))
    };
    let nearest = areas.iter().min_by_key(|a| far(a)).copied();
    let area = nearest.ok_or_else(|| Error::Lost("there is no monitor".into()))?;
    // As the desktop has set it for all programs.
    let set = resource_manager::new_from_default(connection).ok();
    let dpi = set.and_then(|s| s.get_value::<f32>("Xft.dpi", "").ok().flatten());
    let scale = dpi.map_or(1.0, |dpi| (dpi / 96.0).clamp(1.0, 4.0));
    Ok((area, scale))
}

impl Window {
    pub fn prepare() -> Result<(), Error> {
        Ok(())
    }

    /// The monitor with the mouse, and its scale.
    pub fn screen() -> Result<(Area, f32), Error> {
        screen_of(&super::server()?, None)
    }

    pub fn screen_at(x: i32, y: i32) -> Result<(Area, f32), Error> {
        screen_of(&super::server()?, Some((x, y)))
    }

    pub fn open(at: Area, picture: Bitmap) -> Result<Self, Error> {
        let server = super::server()?;
        server.has_our_pixels()?;
        let (window, context) = make(&server, at).map_err(lost)?;
        Ok(Self {
            server,
            window,
            context,
            picture,
            is_lost: false,
        })
    }

    pub fn show(&mut self, at: Area, picture: Bitmap) -> Result<(), Error> {
        self.picture = picture;
        self.place(at);
        self.draw().map_err(lost)
    }

    pub fn place(&mut self, at: Area) {
        let to = ConfigureWindowAux::new()
            .x(at.x)
            .y(at.y)
            .width(u32::from(side(at.width)))
            .height(u32::from(side(at.height)));
        let connection = &self.server.connection;
        let _ = connection.configure_window(self.window, &to);
        let _ = connection.flush();
    }

    /// Above all others, where it is not.
    pub fn raise(&mut self) {
        let connection = &self.server.connection;
        let all = connection.query_tree(self.server.root);
        let Some(all) = all.ok().and_then(|a| a.reply().ok()) else {
            self.is_lost = true;
            return;
        };
        if all.children.last() != Some(&self.window) {
            let up = ConfigureWindowAux::new().stack_mode(StackMode::ABOVE);
            let _ = connection.configure_window(self.window, &up);
            let _ = connection.flush();
        }
    }

    pub fn events(&mut self) -> Vec<Mouse> {
        let mut events = Vec::new();
        let mut draws = false;
        loop {
            match self.server.connection.poll_for_event() {
                Ok(None) => break,
                Err(_) => {
                    self.is_lost = true;
                    break;
                }
                Ok(Some(event)) => match event {
                    Event::ButtonPress(e) if e.detail == 1 => {
                        events.push(Mouse::Down(e.root_x.into(), e.root_y.into()));
                    }
                    Event::ButtonRelease(e) if e.detail == 1 => {
                        events.push(Mouse::Up(e.root_x.into(), e.root_y.into()));
                    }
                    Event::MotionNotify(e) => {
                        events.push(Mouse::Moved(e.root_x.into(), e.root_y.into()));
                    }
                    Event::Expose(e) if e.count == 0 => draws = true,
                    Event::DestroyNotify(e) if e.window == self.window => self.is_lost = true,
                    _ => {}
                },
            }
        }
        if draws {
            let _ = self.draw();
        }
        events
    }

    pub fn is_lost(&self) -> bool {
        self.is_lost
    }

    pub fn close(&mut self) {
        let connection = &self.server.connection;
        let _ = connection.destroy_window(self.window);
        let _ = connection.flush();
    }

    fn draw(&self) -> Result<(), ReplyError> {
        let connection = &self.server.connection;
        let row = self.picture.row();
        let mut y = 0i16;
        for rows in self.picture.data.chunks(ROWS * row) {
            let count = u16::try_from(rows.len() / row).unwrap_or(0);
            connection.put_image(
                ImageFormat::Z_PIXMAP,
                self.window,
                self.context,
                u16::try_from(self.picture.width).unwrap_or(0),
                count,
                0,
                y,
                0,
                self.server.depth(),
                rows,
            )?;
            y += count.cast_signed();
        }
        connection.flush()?;
        Ok(())
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        self.close();
    }
}

fn make(server: &Server, at: Area) -> Result<(u32, Gcontext), ReplyOrIdError> {
    let connection = &server.connection;
    let window = connection.generate_id()?;
    let how = CreateWindowAux::new()
        .background_pixel(0)
        .override_redirect(1)
        .event_mask(
            EventMask::EXPOSURE
                | EventMask::STRUCTURE_NOTIFY
                | EventMask::BUTTON_PRESS
                | EventMask::BUTTON_RELEASE
                | EventMask::BUTTON1_MOTION,
        );
    connection
        .create_window(
            COPY_DEPTH_FROM_PARENT,
            window,
            server.root,
            short(at.x),
            short(at.y),
            side(at.width),
            side(at.height),
            0,
            WindowClass::INPUT_OUTPUT,
            COPY_FROM_PARENT,
            &how,
        )?
        .check()?;
    let known_as = b"outpost-panel\0Outpost\0";
    let (class, string) = (AtomEnum::WM_CLASS, AtomEnum::STRING);
    connection.change_property8(PropMode::REPLACE, window, class, string, known_as)?;
    connection.change_property8(
        PropMode::REPLACE,
        window,
        AtomEnum::WM_NAME,
        string,
        b"Outpost",
    )?;
    let context = connection.generate_id()?;
    connection.create_gc(context, window, &CreateGCAux::new())?;
    connection.map_window(window)?.check()?;
    Ok((window, context))
}
