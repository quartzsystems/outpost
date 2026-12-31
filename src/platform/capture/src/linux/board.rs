// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A window on a device that shows the technician's own screen. Whoever is
//! there moves it, sizes it and closes it; it takes no other input. The X
//! server takes it away when this process ends.

use std::{
    borrow::Cow,
    sync::{Arc, Mutex, PoisonError},
    thread,
};

use x11rb::{
    COPY_DEPTH_FROM_PARENT, COPY_FROM_PARENT,
    connection::{Connection, RequestConnection},
    errors::{ReplyError, ReplyOrIdError},
    protocol::{
        Event,
        xproto::{
            AtomEnum, ClientMessageEvent, ConnectionExt as _, CreateGCAux, CreateWindowAux,
            EventMask, Gcontext, ImageFormat, PropMode, Rectangle, Window, WindowClass,
        },
    },
    wrapper::ConnectionExt as _,
};

use super::server::{Server, lost};
use crate::{Bitmap, Error};

type Newest = Arc<Mutex<Option<Arc<Bitmap>>>>;

/// What the window is told: by whom, and what it means.
#[derive(Clone, Copy)]
struct Names {
    /// From the window manager, which asks for nothing but to close it.
    protocols: u32,
    close: u32,
    /// From here: there is a new picture.
    show: u32,
    end: u32,
}

/// The window, for as long as this is there.
pub struct Board {
    server: Arc<Server>,
    window: Window,
    names: Names,
    newest: Newest,
    thread: Option<thread::JoinHandle<()>>,
}

impl Board {
    /// Opens it, without taking the keyboard from what people do. `closed` is
    /// told once if one of them closes it.
    pub fn open(title: &str, closed: impl FnOnce() + Send + 'static) -> Result<Self, Error> {
        let server = super::server()?;
        server.has_our_pixels()?;
        let title = title.replace(char::is_control, " ");
        let (window, names, context, size) = make(&server, &title).map_err(lost)?;
        let (server, newest) = (Arc::new(server), Newest::default());
        let mut view = View {
            server: server.clone(),
            window,
            context,
            names,
            newest: newest.clone(),
            size,
        };
        let thread = thread::spawn(move || {
            if view.run() {
                closed();
            }
        });
        Ok(Self {
            server,
            window,
            names,
            newest,
            thread: Some(thread),
        })
    }

    /// Shows a picture, as large as the window has room for.
    pub fn show(&self, picture: Arc<Bitmap>) {
        let mut newest = self.newest.lock().unwrap_or_else(PoisonError::into_inner);
        // One that waits to be drawn is replaced, not queued.
        let waits = newest.replace(picture).is_some();
        drop(newest);
        if !waits {
            self.tell(self.names.show);
        }
    }

    fn tell(&self, what: u32) {
        let message = ClientMessageEvent::new(32, self.window, what, [0; 5]);
        let connection = &self.server.connection;
        // Without a mask it goes to whoever made the window.
        let _ = connection.send_event(false, self.window, EventMask::NO_EVENT, message);
        let _ = connection.flush();
    }
}

impl Drop for Board {
    fn drop(&mut self) {
        self.tell(self.names.end);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Two thirds of the display that has the mouse, in its middle.
fn place(server: &Server) -> Result<Rectangle, ReplyError> {
    let at = server.connection.query_pointer(server.root)?.reply()?;
    let (x, y) = (i32::from(at.root_x), i32::from(at.root_y));
    let displays = server.displays().unwrap_or_default();
    let has_mouse = |d: &&crate::Display| {
        let (w, h) = (d.width.cast_signed(), d.height.cast_signed());
        (d.x..d.x + w).contains(&x) && (d.y..d.y + h).contains(&y)
    };
    let display = displays.iter().find(has_mouse).or(displays.first());
    let (left, top, width, height) = display.map_or((0, 0, 800, 600), |d| {
        (d.x, d.y, d.width.cast_signed(), d.height.cast_signed())
    });
    let (w, h) = ((width * 2 / 3).max(320), (height * 2 / 3).max(240));
    let place = |v: i32| i16::try_from(v).unwrap_or(0);
    let side = |v: i32| u16::try_from(v).unwrap_or(320);
    Ok(Rectangle {
        x: place(left + (width - w) / 2),
        y: place(top + (height - h) / 2),
        width: side(w),
        height: side(h),
    })
}

type Made = (Window, Names, Gcontext, (u16, u16));

fn make(server: &Server, title: &str) -> Result<Made, ReplyOrIdError> {
    let connection = &server.connection;
    let atom = |name: &str| -> Result<u32, ReplyError> {
        let atom = connection.intern_atom(false, name.as_bytes())?;
        Ok(atom.reply()?.atom)
    };
    let names = Names {
        protocols: atom("WM_PROTOCOLS")?,
        close: atom("WM_DELETE_WINDOW")?,
        show: atom("_OUTPOST_SHOW")?,
        end: atom("_OUTPOST_END")?,
    };
    let at = place(server)?;
    let window = connection.generate_id()?;
    let how = CreateWindowAux::new()
        .background_pixel(0)
        .event_mask(EventMask::EXPOSURE | EventMask::STRUCTURE_NOTIFY);
    connection
        .create_window(
            COPY_DEPTH_FROM_PARENT,
            window,
            server.root,
            at.x,
            at.y,
            at.width,
            at.height,
            0,
            WindowClass::INPUT_OUTPUT,
            COPY_FROM_PARENT,
            &how,
        )?
        .check()?;
    let replace = PropMode::REPLACE;
    let text = atom("UTF8_STRING")?;
    let (name, class) = (atom("_NET_WM_NAME")?, AtomEnum::WM_CLASS);
    connection.change_property8(replace, window, name, text, title.as_bytes())?;
    let title = title.as_bytes();
    let (string, old) = (AtomEnum::STRING, AtomEnum::WM_NAME);
    connection.change_property8(replace, window, old, string, title)?;
    let known_as = b"outpost-remote-agent\0Outpost\0";
    connection.change_property8(replace, window, class, string, known_as)?;
    let protocols = [names.close];
    connection.change_property32(replace, window, names.protocols, AtomEnum::ATOM, &protocols)?;
    // It comes to the front, and the keyboard stays where it is.
    let time = atom("_NET_WM_USER_TIME")?;
    connection.change_property32(replace, window, time, AtomEnum::CARDINAL, &[0])?;
    let context = connection.generate_id()?;
    connection.create_gc(context, window, &CreateGCAux::new().foreground(0))?;
    connection.map_window(window)?.check()?;
    Ok((window, names, context, (at.width, at.height)))
}

/// The window's own half.
struct View {
    server: Arc<Server>,
    window: Window,
    context: Gcontext,
    names: Names,
    newest: Newest,
    size: (u16, u16),
}

impl View {
    /// Draws until it is over; whether somebody at the device closed it.
    fn run(&mut self) -> bool {
        let mut shown: Option<Arc<Bitmap>> = None;
        let closed = loop {
            let Ok(event) = self.server.connection.wait_for_event() else {
                break true;
            };
            let is_ours = |window| window == self.window;
            let drawn = match event {
                Event::ClientMessage(e) if is_ours(e.window) => {
                    if e.type_ == self.names.end {
                        break false;
                    }
                    if e.type_ == self.names.protocols && e.data.as_data32()[0] == self.names.close
                    {
                        break true;
                    }
                    if e.type_ != self.names.show {
                        continue;
                    }
                    let mut newest = self.newest.lock().unwrap_or_else(PoisonError::into_inner);
                    shown = newest.take().or(shown);
                    drop(newest);
                    self.draw(shown.as_deref())
                }
                Event::ConfigureNotify(e) if is_ours(e.window) => {
                    let size = (e.width, e.height);
                    if size == std::mem::replace(&mut self.size, size) {
                        continue;
                    }
                    self.draw(shown.as_deref())
                }
                // More of them follow.
                Event::Expose(e) if is_ours(e.window) && e.count == 0 => {
                    self.draw(shown.as_deref())
                }
                Event::DestroyNotify(e) if is_ours(e.window) => break true,
                _ => continue,
            };
            // The next one may be drawn, and if the server is gone, so is the
            // window.
            let _: Result<(), ReplyError> = drawn;
        };
        let _ = self.server.connection.destroy_window(self.window);
        let _ = self.server.connection.flush();
        closed
    }

    /// The picture and black around it.
    fn draw(&self, picture: Option<&Bitmap>) -> Result<(), ReplyError> {
        let connection = &self.server.connection;
        let (width, height) = self.size;
        let Some(picture) = picture.filter(|p| p.width > 0 && p.height > 0) else {
            return Ok(());
        };
        let at = fitted(
            (picture.width, picture.height),
            (width.into(), height.into()),
        );
        let bars = [
            (0, 0, width, at.y.unsigned_abs()),
            (
                0,
                at.y + at.height.cast_signed(),
                width,
                height - at.y.unsigned_abs() - at.height,
            ),
            (0, at.y, at.x.unsigned_abs(), at.height),
            (
                at.x + at.width.cast_signed(),
                at.y,
                width - at.x.unsigned_abs() - at.width,
                at.height,
            ),
        ];
        let bars = bars.map(|(x, y, width, height)| Rectangle {
            x,
            y,
            width,
            height,
        });
        connection.poly_fill_rectangle(self.window, self.context, &bars)?;
        if at.width == 0 || at.height == 0 {
            return Ok(());
        }
        let fits = scaled(picture, at.width.into(), at.height.into());
        // As many rows as the server takes at once.
        let row = fits.row();
        let most = connection.maximum_request_bytes().saturating_sub(64) / row;
        let mut y = at.y;
        for rows in fits.data.chunks(most.max(1) * row) {
            let count = u16::try_from(rows.len() / row).unwrap_or(0);
            connection.put_image(
                ImageFormat::Z_PIXMAP,
                self.window,
                self.context,
                at.width,
                count,
                at.x,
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

/// Where a picture goes in a window: all of it, as large as fits, in the
/// middle.
fn fitted(picture: (u32, u32), window: (u32, u32)) -> Rectangle {
    let (pw, ph) = (u64::from(picture.0.max(1)), u64::from(picture.1.max(1)));
    let (ww, wh) = (u64::from(window.0), u64::from(window.1));
    let (w, h) = if ww * ph <= wh * pw {
        (ww, ww * ph / pw)
    } else {
        (wh * pw / ph, wh)
    };
    let place = |v: u64| i16::try_from(v).unwrap_or(0);
    let side = |v: u64| u16::try_from(v).unwrap_or(0);
    Rectangle {
        x: place((ww - w) / 2),
        y: place((wh - h) / 2),
        width: side(w),
        height: side(h),
    }
}

/// The picture at another size: each pixel is mixed of the four next to where
/// it comes from, once the picture is not much too large.
fn scaled(picture: &Bitmap, width: u32, height: u32) -> Cow<'_, Bitmap> {
    let by = (picture.width / width).min(picture.height / height);
    let from = if by > 1 {
        Cow::Owned(picture.smaller(by))
    } else {
        Cow::Borrowed(picture)
    };
    if (from.width, from.height) == (width, height) {
        return from;
    }
    // In 256ths of a pixel, measured from the middle of each.
    let places = |size: u32, of: u32| -> Vec<(usize, usize, u32)> {
        let last = of - 1;
        let place = |i: u32| {
            let at = (u64::from(i) * 2 + 1) * u64::from(of) * 128 / u64::from(size);
            let at = u32::try_from(at.saturating_sub(128)).unwrap_or(0);
            let first = (at >> 8).min(last);
            (first as usize, (first + 1).min(last) as usize, at & 255)
        };
        (0..size).map(place).collect()
    };
    let across = places(width, from.width);
    let mut to = Bitmap::new(width, height);
    let row = from.row();
    let rows = to.data.chunks_exact_mut(width as usize * 4);
    for (to, (above, below, down)) in rows.zip(places(height, from.height)) {
        let above = &from.data[above * row..][..row];
        let below = &from.data[below * row..][..row];
        for (to, (left, right, over)) in to.as_chunks_mut::<4>().0.iter_mut().zip(&across) {
            for c in 0..3 {
                let mix = |line: &[u8]| {
                    let (l, r) = (line[left * 4 + c], line[right * 4 + c]);
                    u32::from(l) * (256 - over) + u32::from(r) * over
                };
                let mixed = (mix(above) * (256 - down) + mix(below) * down) >> 16;
                to[c] = u8::try_from(mixed).unwrap_or(u8::MAX);
            }
        }
    }
    Cow::Owned(to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_fills_the_window_one_way_and_is_in_the_middle_the_other() {
        let at = |r: Rectangle| (r.x, r.y, r.width, r.height);
        assert_eq!(at(fitted((200, 100), (100, 100))), (0, 25, 100, 50));
        assert_eq!(at(fitted((100, 200), (100, 100))), (25, 0, 50, 100));
        assert_eq!(at(fitted((16, 9), (1600, 900))), (0, 0, 1600, 900));
        assert_eq!(at(fitted((0, 0), (0, 0))), (0, 0, 0, 0));
    }

    #[test]
    fn another_size_is_mixed_of_what_is_there() {
        let mut picture = Bitmap::new(2, 1);
        picture.data = vec![0, 0, 0, 0, 200, 100, 40, 0];
        assert!(matches!(scaled(&picture, 2, 1), Cow::Borrowed(_)));
        let wide = scaled(&picture, 4, 2);
        assert_eq!((wide.width, wide.height), (4, 2));
        assert_eq!(wide.data[..3], [0, 0, 0], "its edge is its own");
        assert_eq!(wide.data[4..7], [50, 25, 10]);
        assert_eq!(wide.data[12..15], [200, 100, 40]);
        assert_eq!(scaled(&picture, 1, 1).data[..3], [100, 50, 20]);
        assert_eq!(scaled(&Bitmap::new(100, 60), 7, 5).data.len(), 7 * 5 * 4);
    }
}
