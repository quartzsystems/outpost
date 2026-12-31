// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Pictures of an X server's screen or of one of its windows: the server says
//! what was drawn on, and writes it into memory that both see.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    io::Errno,
};
use x11rb::{
    connection::{Connection, RequestConnection},
    errors::{ReplyError, ReplyOrIdError},
    protocol::{
        Event,
        composite::{ConnectionExt as _, Redirect},
        damage::{ConnectionExt as _, Damage, ReportLevel},
        randr::{self, ConnectionExt as _, NotifyMask},
        shm::ConnectionExt as _,
        xfixes::{ConnectionExt as _, CursorNotifyMask, Region},
        xinput::{self, ConnectionExt as _, EventMask as InputMask, XIEventMask},
        xproto::{
            ChangeWindowAttributesAux, ConnectionExt as _, Drawable, EventMask, ImageFormat,
            MapState, Window,
        },
    },
};

use super::{
    memory::Memory,
    server::{Server, failed, lost},
};
use crate::{Bitmap, Change, Cursor, Display, Error, Picture, Pixels, Shape, Source, now_us};

/// Not more often than screens show something new.
const EVERY: Duration = Duration::from_millis(16);
/// Every master device: XInput's number for them.
const MASTERS: u16 = 1;

/// Rows of a picture, from the first to before the last.
type Rows = std::ops::Range<u32>;

fn together(a: Rows, b: Rows) -> Rows {
    if a.is_empty() {
        b
    } else {
        a.start.min(b.start)..a.end.max(b.end)
    }
}

/// What is looked at.
enum Of {
    Display(Display),
    Window,
}

pub struct Screen {
    server: Server,
    of: Of,
    /// Where the pointer and what was drawn on are told in: the root, or the
    /// window.
    window: Window,
    /// Where the pixels are: the root, or what the window is drawn into.
    drawable: Drawable,
    /// The picture within that.
    x: i16,
    y: i16,
    width: u32,
    height: u32,
    /// The window's own size, which may be odd.
    whole: (u16, u16),
    memory: Option<Memory>,
    damage: Damage,
    region: Region,
    /// Rows that were drawn on since they were read.
    drawn: Rows,
    drawn_us: i64,
    due: Instant,
    bitmap: Arc<Bitmap>,
    /// Drawn into the pictures instead of told.
    with_cursor: bool,
    cursor: Option<Cursor>,
    shape: Option<Arc<Shape>>,
    /// The server says so when it changes.
    look_changed: bool,
}

impl Screen {
    pub fn of_display(server: Server, display: Display, with_cursor: bool) -> Result<Self, Error> {
        server.has_our_pixels()?;
        let at = |v: i32| i16::try_from(v).map_err(failed);
        let place = (at(display.x)?, at(display.y)?);
        // Encoders want even sides; a device's display is told as it is.
        let size = if with_cursor {
            (even(display.width), even(display.height))
        } else {
            (display.width, display.height)
        };
        let root = server.root;
        let events = NotifyMask::SCREEN_CHANGE | NotifyMask::CRTC_CHANGE;
        if has(&server, randr::X11_EXTENSION_NAME) {
            server
                .connection
                .randr_select_input(root, events)
                .map_err(lost)?;
        }
        Self::open(
            server,
            Of::Display(display),
            (root, root),
            place,
            size,
            (0, 0),
            with_cursor,
        )
    }

    #[must_use]
    pub fn plain(self) -> Self {
        Self {
            memory: None,
            ..self
        }
    }

    pub fn of_window(server: Server, window: isize) -> Result<Self, Error> {
        let gone = |_: ReplyError| Error::Failed("the window was closed".into());
        let window = Window::try_from(window).map_err(failed)?;
        let connection = &server.connection;
        // From here on the server says what becomes of it.
        let events = ChangeWindowAttributesAux::new().event_mask(EventMask::STRUCTURE_NOTIFY);
        connection
            .change_window_attributes(window, &events)
            .map_err(lost)?
            .check()
            .map_err(gone)?;
        let about = connection.get_window_attributes(window).map_err(lost)?;
        if about.reply().map_err(gone)?.map_state != MapState::VIEWABLE {
            return Err(Error::Lost("the window is not shown now".into()));
        }
        let size = connection.get_geometry(window).map_err(lost)?;
        let size = size.reply().map_err(gone)?;
        // Drawn by itself, whatever is in front of it. That ends with the
        // connection.
        let pixmap = (|| -> Result<Drawable, ReplyOrIdError> {
            connection.composite_query_version(0, 4)?.reply()?;
            connection
                .composite_redirect_window(window, Redirect::AUTOMATIC)?
                .check()?;
            let pixmap = connection.generate_id()?;
            connection
                .composite_name_window_pixmap(window, pixmap)?
                .check()?;
            Ok(pixmap)
        })()
        .map_err(lost)?;
        let depth = size.depth;
        if depth != 24 && depth != 32 {
            return Err(Error::Failed(format!(
                "the window has a color depth of {depth}, which is not supported"
            )));
        }
        let border = i16::try_from(size.border_width).unwrap_or(0);
        Self::open(
            server,
            Of::Window,
            (window, pixmap),
            (border, border),
            (even(size.width.into()), even(size.height.into())),
            (size.width, size.height),
            true,
        )
    }

    fn open(
        server: Server,
        of: Of,
        (window, drawable): (Window, Drawable),
        (x, y): (i16, i16),
        (width, height): (u32, u32),
        whole: (u16, u16),
        with_cursor: bool,
    ) -> Result<Self, Error> {
        let bitmap = Bitmap::new(width, height);
        let memory = Memory::new(&server, bitmap.data.len()).ok();
        let (damage, region) = watch(&server, window)
            .map_err(|e| Error::Failed(format!("the X server does not say what changes: {e}")))?;
        Ok(Self {
            server,
            of,
            window,
            drawable,
            x,
            y,
            width,
            height,
            whole,
            memory,
            damage,
            region,
            drawn: 0..height,
            drawn_us: now_us(),
            due: Instant::now(),
            bitmap: Arc::new(bitmap),
            with_cursor,
            cursor: None,
            shape: None,
            look_changed: true,
        })
    }

    /// Takes all the server has said so far.
    fn listen(&mut self) -> Result<(), Error> {
        while let Some(event) = self.server.connection.poll_for_event().map_err(lost)? {
            match event {
                Event::DamageNotify(_) => self.look_what_was_drawn().map_err(lost)?,
                Event::XfixesCursorNotify(_) => self.look_changed = true,
                Event::RandrScreenChangeNotify(_) | Event::RandrNotify(_) => {
                    if let Of::Display(display) = &self.of
                        && !self.server.displays()?.contains(display)
                    {
                        return Err(Error::Lost("it has another size or place".into()));
                    }
                }
                Event::ConfigureNotify(e)
                    if e.window == self.window && (e.width, e.height) != self.whole =>
                {
                    return Err(Error::Lost("it changed its size".into()));
                }
                // It is drawn into something new.
                Event::MapNotify(e) if e.window == self.window => {
                    return Err(Error::Lost("it was hidden for a while".into()));
                }
                Event::DestroyNotify(e) if e.window == self.window => {
                    return Err(Error::Lost("it is not there any more".into()));
                }
                // That the pointer moved is looked at anyway.
                _ => {}
            }
        }
        Ok(())
    }

    fn look_what_was_drawn(&mut self) -> Result<(), ReplyError> {
        let connection = &self.server.connection;
        // What is drawn from here on is told again.
        connection.damage_subtract(self.damage, x11rb::NONE, self.region)?;
        let drawn = connection.xfixes_fetch_region(self.region)?.reply()?;
        let (left, top) = match self.of {
            Of::Display(_) => (i32::from(self.x), i32::from(self.y)),
            Of::Window => (0, 0),
        };
        let within = |v: i32, most: u32| u32::try_from(v).unwrap_or(0).min(most);
        for r in drawn.rectangles {
            let (x, y) = (i32::from(r.x) - left, i32::from(r.y) - top);
            let across = within(x, self.width)..within(x + i32::from(r.width), self.width);
            let down = within(y, self.height)..within(y + i32::from(r.height), self.height);
            if across.is_empty() || down.is_empty() {
                continue;
            }
            if self.drawn.is_empty() {
                self.drawn_us = now_us();
            }
            self.drawn = together(self.drawn.clone(), down);
        }
        Ok(())
    }

    /// Reads the rows that were drawn on; whether they are any different.
    fn read(&mut self) -> Result<bool, ReplyError> {
        let rows = std::mem::replace(&mut self.drawn, 0..0);
        let connection = &self.server.connection;
        let row = self.bitmap.row();
        let place = rows.start as usize * row..rows.end as usize * row;
        let side = |v: u32| u16::try_from(v).unwrap_or(u16::MAX);
        let y = self.y.saturating_add_unsigned(side(rows.start));
        let (width, height) = (side(self.width), side(rows.end - rows.start));
        let reply;
        let new = if let Some(memory) = &self.memory {
            connection
                .shm_get_image(
                    self.drawable,
                    self.x,
                    y,
                    width,
                    height,
                    !0,
                    ImageFormat::Z_PIXMAP.into(),
                    memory.segment,
                    u32::try_from(place.start).unwrap_or(0),
                )?
                .reply()?;
            &memory.bytes()[place.clone()]
        } else {
            let format = ImageFormat::Z_PIXMAP;
            reply = connection
                .get_image(format, self.drawable, self.x, y, width, height, !0)?
                .reply()?;
            &reply.data[..]
        };
        if new.len() != place.len() || self.bitmap.data[place.clone()] == *new {
            return Ok(false);
        }
        // Whoever has the one before keeps it.
        Arc::make_mut(&mut self.bitmap).data[place].copy_from_slice(new);
        Ok(true)
    }

    fn look_at_cursor(&mut self, change: &mut Change) -> Result<(), ReplyError> {
        let connection = &self.server.connection;
        if std::mem::take(&mut self.look_changed) {
            let image = connection.xfixes_get_cursor_image()?.reply()?;
            let shape = Shape {
                width: image.width.into(),
                height: image.height.into(),
                hot_x: image.xhot.into(),
                hot_y: image.yhot.into(),
                rgba: apart(&image.cursor_image),
            };
            self.shape = Some(Arc::new(shape.clone()));
            change.shape = Some(shape);
        }
        let at = connection.query_pointer(self.window)?.reply()?;
        let (left, top) = match self.of {
            Of::Display(_) => (self.x, self.y),
            Of::Window => (0, 0),
        };
        let (x, y) = (
            i32::from(at.win_x) - i32::from(left),
            i32::from(at.win_y) - i32::from(top),
        );
        let within = |at: i32, size: u32| u32::try_from(at).is_ok_and(|at| at < size);
        let cursor = Cursor {
            x,
            y,
            visible: at.same_screen && within(x, self.width) && within(y, self.height),
        };
        if self.cursor != Some(cursor) {
            self.cursor = Some(cursor);
            change.cursor = Some(cursor);
        }
        Ok(())
    }

    /// What a request that failed means: the server may only be about to say
    /// that the window was closed.
    fn went(&self, e: ReplyError) -> Error {
        let is_window = matches!(self.of, Of::Window);
        if is_window && matches!(e, ReplyError::X11Error(_)) {
            Error::Lost("it is not there any more".into())
        } else {
            lost(e)
        }
    }

    /// Waits until the server says something.
    fn wait(&self, most: Duration) -> Result<(), Error> {
        let stream = self.server.connection.stream();
        let most = Timespec::try_from(most).ok();
        match poll(&mut [PollFd::new(stream, PollFlags::IN)], most.as_ref()) {
            Ok(_) | Err(Errno::INTR) => Ok(()),
            Err(e) => Err(failed(e)),
        }
    }
}

fn even(side: u32) -> u32 {
    (side & !1).max(2)
}

fn has(server: &Server, extension: &'static str) -> bool {
    let known = server.connection.extension_information(extension);
    matches!(known, Ok(Some(_)))
}

/// Has the server say when something is drawn, and when the pointer moves or
/// looks different.
fn watch(server: &Server, window: Window) -> Result<(Damage, Region), ReplyOrIdError> {
    let connection = &server.connection;
    connection.xfixes_query_version(5, 0)?.reply()?;
    connection.damage_query_version(1, 1)?.reply()?;
    let region = connection.generate_id()?;
    connection.xfixes_create_region(region, &[])?.check()?;
    let damage = connection.generate_id()?;
    connection
        .damage_create(damage, window, ReportLevel::NON_EMPTY)?
        .check()?;
    let root = server.root;
    connection
        .xfixes_select_cursor_input(root, CursorNotifyMask::DISPLAY_CURSOR)?
        .check()?;
    // Without it, moves are only seen when somebody looks.
    if has(server, xinput::X11_EXTENSION_NAME) {
        connection.xinput_xi_query_version(2, 2)?.reply()?;
        let moves = InputMask {
            deviceid: MASTERS,
            mask: vec![XIEventMask::RAW_MOTION],
        };
        connection.xinput_xi_select_events(root, &[moves])?;
    }
    Ok((damage, region))
}

/// Red, green, blue and opacity by themselves, of what the server has
/// multiplied.
fn apart(pixels: &[u32]) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(pixels.len() * 4);
    for pixel in pixels {
        let [b, g, r, a] = pixel.to_le_bytes();
        let whole = |v: u8| {
            let whole = u32::from(v) * 255 / u32::from(a).max(1);
            u8::try_from(whole).unwrap_or(u8::MAX)
        };
        rgba.extend([whole(r), whole(g), whole(b), a]);
    }
    rgba
}

/// The picture with the cursor in it.
fn drawn(bitmap: &Bitmap, cursor: Cursor, shape: &Shape) -> Bitmap {
    let mut bitmap = bitmap.clone();
    let row = bitmap.row();
    let (left, top) = (
        cursor.x - shape.hot_x.cast_signed(),
        cursor.y - shape.hot_y.cast_signed(),
    );
    let places = (0..shape.height).flat_map(|y| (0..shape.width).map(move |x| (x, y)));
    for ((x, y), [r, g, b, a]) in places.zip(shape.rgba.as_chunks::<4>().0) {
        let at = |v: u32, from: i32, size: u32| {
            let at = u32::try_from(from + v.cast_signed()).ok()?;
            (at < size).then_some(at as usize)
        };
        let (Some(x), Some(y)) = (at(x, left, bitmap.width), at(y, top, bitmap.height)) else {
            continue;
        };
        let place = y * row + x * 4;
        for (to, from) in bitmap.data[place..place + 3].iter_mut().zip([b, g, r]) {
            let a = u32::from(*a);
            let mixed = (u32::from(*from) * a + u32::from(*to) * (255 - a)) / 255;
            *to = u8::try_from(mixed).unwrap_or(u8::MAX);
        }
    }
    bitmap
}

impl Source for Screen {
    fn name(&self) -> &'static str {
        if self.memory.is_some() {
            "X11, shared memory"
        } else {
            "X11"
        }
    }

    fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn next(&mut self, wait: Duration) -> Result<Change, Error> {
        let until = Instant::now() + wait;
        loop {
            self.listen()?;
            let mut change = Change::default();
            self.look_at_cursor(&mut change).map_err(|e| self.went(e))?;
            let moved = change.cursor.is_some() || change.shape.is_some();
            let now = Instant::now();
            let mut new = false;
            if !self.drawn.is_empty() && now >= self.due {
                self.due = now + EVERY;
                new = self.read().map_err(|e| self.went(e))?;
            }
            // Its own damage is none: the cursor moved within the picture.
            let redraw = self.with_cursor && moved;
            if new || redraw {
                let pixels = match (self.cursor, &self.shape) {
                    (Some(cursor), Some(shape)) if self.with_cursor && cursor.visible => {
                        Arc::new(drawn(&self.bitmap, cursor, shape))
                    }
                    _ => self.bitmap.clone(),
                };
                let captured_us = now_us();
                change.picture = Some(Picture {
                    width: self.width,
                    height: self.height,
                    changed_us: if new { self.drawn_us } else { captured_us },
                    captured_us,
                    pixels: Pixels::Memory(pixels),
                });
            }
            if self.with_cursor {
                (change.cursor, change.shape) = (None, None);
            }
            if change.picture.is_some() || change.cursor.is_some() || change.shape.is_some() {
                return Ok(change);
            }
            let now = Instant::now();
            if now >= until {
                return Ok(change);
            }
            let next = if self.drawn.is_empty() {
                until
            } else {
                until.min(self.due)
            };
            self.wait(next.saturating_duration_since(now))?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cursor_is_drawn_where_it_is_and_not_beyond_the_edge() {
        let ground = Bitmap {
            width: 2,
            height: 2,
            data: vec![100; 16],
        };
        let shape = Shape {
            width: 2,
            height: 1,
            hot_x: 1,
            hot_y: 0,
            rgba: vec![255, 0, 0, 255, 0, 0, 200, 128],
        };
        let at = |x, y| Cursor {
            x,
            y,
            visible: true,
        };
        let both = drawn(&ground, at(1, 1), &shape).data;
        assert_eq!(both[..8], [100; 8]);
        assert_eq!(both[8..11], [0, 0, 255], "opaque red");
        assert_eq!(both[12..15], [150, 49, 49], "half blue");
        let half = drawn(&ground, at(0, 0), &shape).data;
        assert_eq!(half[..3], [150, 49, 49]);
        assert_eq!(half[4..], [100; 12]);
    }

    #[test]
    fn a_cursor_s_colors_are_told_apart_from_its_opacity() {
        assert_eq!(apart(&[0x8040_0020, 0]), [127, 0, 63, 128, 0, 0, 0, 0]);
    }
}
