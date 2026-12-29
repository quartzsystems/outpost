// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Plain GDI: copies the screen and compares, some times a second. For
//! devices whose graphics adapter has no Desktop Duplication.

use std::{
    sync::Arc,
    thread::sleep,
    time::{Duration, Instant},
};

use windows::Win32::{
    Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleDC,
        CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, GetDC, HBITMAP, HDC,
        HGDIOBJ, ReleaseDC, SRCCOPY, SelectObject,
    },
    UI::WindowsAndMessaging::{
        CURSOR_SHOWING, CURSORINFO, DI_NORMAL, DrawIconEx, GetCursorInfo, GetIconInfo, HCURSOR,
        HICON, ICONINFO,
    },
};

use super::cursor::{self, Pixel};
use crate::{Bitmap, Change, Cursor, Display, Error, Picture, Pixels, Shape, Source, now_us};

const EVERY: Duration = Duration::from_millis(66);
/// Cursors are drawn into a square of this size.
const CURSOR: u32 = 64;

/// The screen's device context.
struct Screen(HDC);

impl Screen {
    fn get() -> Self {
        // SAFETY: without a window it is the whole screen's.
        Self(unsafe { GetDC(None) })
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        // SAFETY: it came from GetDC, and is given back once.
        unsafe { ReleaseDC(None, self.0) };
    }
}

/// A bitmap that GDI draws into and we read.
struct Canvas {
    dc: HDC,
    bitmap: HBITMAP,
    before: HGDIOBJ,
    bits: *mut u8,
    size: usize,
}

impl Canvas {
    fn new(width: u32, height: u32) -> Result<Self, Error> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: u32::try_from(size_of::<BITMAPINFOHEADER>()).unwrap_or(0),
                biWidth: width.cast_signed(),
                // From the top down.
                biHeight: -height.cast_signed(),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..BITMAPINFOHEADER::default()
            },
            ..BITMAPINFO::default()
        };
        let mut bits = std::ptr::null_mut();
        // SAFETY: the structure and the out-pointer are live; what is made is
        // owned by the canvas and given back when it is dropped.
        unsafe {
            let dc = CreateCompatibleDC(None);
            let made = CreateDIBSection(
                Some(dc),
                &raw const info,
                DIB_RGB_COLORS,
                &raw mut bits,
                None,
                0,
            );
            match made {
                Ok(bitmap) if !bits.is_null() => Ok(Self {
                    dc,
                    bitmap,
                    before: SelectObject(dc, bitmap.into()),
                    bits: bits.cast(),
                    size: width as usize * height as usize * 4,
                }),
                _ => {
                    let _ = DeleteDC(dc);
                    Err(Error::Failed("GDI has no room for a picture".into()))
                }
            }
        }
    }

    fn bytes(&mut self) -> &mut [u8] {
        // SAFETY: the section has four bytes a pixel and lives as long as the
        // canvas; GDI is done with it after the flush.
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, self.size)
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: all of it was made in `new`, and is given back once.
        unsafe {
            SelectObject(self.dc, self.before);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

pub struct Gdi {
    display: Display,
    canvas: Canvas,
    last: Option<Arc<Bitmap>>,
    due: Instant,
    cursor: Option<Cursor>,
    icon: HCURSOR,
}

impl Gdi {
    pub fn open(display: &Display) -> Result<Self, Error> {
        Ok(Self {
            canvas: Canvas::new(display.width, display.height)?,
            display: display.clone(),
            last: None,
            due: Instant::now(),
            cursor: None,
            icon: HCURSOR::default(),
        })
    }

    fn look_at_cursor(&mut self, change: &mut Change) {
        let mut info = CURSORINFO {
            cbSize: u32::try_from(size_of::<CURSORINFO>()).unwrap_or(0),
            ..CURSORINFO::default()
        };
        // SAFETY: the structure is live and says how large it is.
        if unsafe { GetCursorInfo(&raw mut info) }.is_err() {
            return;
        }
        let (x, y) = (
            info.ptScreenPos.x - self.display.x,
            info.ptScreenPos.y - self.display.y,
        );
        // Each display says so for itself: the cursor is on one of them.
        let within = |at: i32, size: u32| u32::try_from(at).is_ok_and(|at| at < size);
        let here = within(x, self.display.width) && within(y, self.display.height);
        let cursor = Cursor {
            x,
            y,
            visible: here && info.flags == CURSOR_SHOWING,
        };
        if self.cursor != Some(cursor) {
            self.cursor = Some(cursor);
            change.cursor = Some(cursor);
        }
        if info.hCursor != self.icon && !info.hCursor.is_invalid() {
            self.icon = info.hCursor;
            change.shape = drawn(info.hCursor.into());
        }
    }
}

/// Draws a cursor on black and on white: the difference says how much of it
/// can be seen through.
fn drawn(icon: HICON) -> Option<Shape> {
    let mut hot = ICONINFO::default();
    // SAFETY: the structure is live. The two bitmaps it gets are ours to
    // delete.
    unsafe {
        GetIconInfo(icon, &raw mut hot).ok()?;
        let _ = DeleteObject(hot.hbmMask.into());
        let _ = DeleteObject(hot.hbmColor.into());
    }
    let on = |ground: u8| -> Option<Vec<u8>> {
        let mut canvas = Canvas::new(CURSOR, CURSOR).ok()?;
        canvas.bytes().fill(ground);
        // SAFETY: the canvas is alive, and an icon that is gone meanwhile
        // only makes this fail.
        unsafe { DrawIconEx(canvas.dc, 0, 0, icon, 0, 0, 0, None, DI_NORMAL) }.ok()?;
        Some(canvas.bytes().to_vec())
    };
    let (black, white) = (on(0)?, on(255)?);
    let pixels: Vec<Pixel> = black
        .as_chunks::<4>()
        .0
        .iter()
        .zip(white.as_chunks::<4>().0)
        .map(|(b, w)| {
            let through = i32::from(w[1]) - i32::from(b[1]);
            if through < 0 {
                return Pixel::Invert;
            }
            let opacity = u8::try_from(255 - through).unwrap_or(255);
            if opacity == 0 {
                return Pixel::Clear;
            }
            let whole =
                |v: u8| u8::try_from(u32::from(v) * 255 / u32::from(opacity)).unwrap_or(255);
            Pixel::Color([whole(b[2]), whole(b[1]), whole(b[0]), opacity])
        })
        .collect();
    Some(cursor::shape(
        CURSOR,
        CURSOR,
        (hot.xHotspot, hot.yHotspot),
        &pixels,
    ))
}

impl Source for Gdi {
    fn name(&self) -> &'static str {
        "GDI"
    }

    fn size(&self) -> (u32, u32) {
        (self.display.width, self.display.height)
    }

    fn next(&mut self, wait: Duration) -> Result<Change, Error> {
        let left = self.due.saturating_duration_since(Instant::now());
        if left > wait {
            sleep(wait);
            return Ok(Change::default());
        }
        sleep(left);
        self.due = Instant::now() + EVERY;
        if service::desktop::follow().map_err(|e| Error::Lost(e.to_string()))? {
            return Err(Error::Lost("another desktop has the input".into()));
        }
        let now = super::displays()?;
        if !now.contains(&self.display) {
            return Err(Error::Lost("it has another size or place".into()));
        }
        let mut change = Change::default();
        let changed_us = now_us();
        let (width, height) = (self.display.width, self.display.height);
        let screen = Screen::get();
        // SAFETY: both contexts are alive, and the canvas is as large as what
        // is copied.
        unsafe {
            BitBlt(
                self.canvas.dc,
                0,
                0,
                width.cast_signed(),
                height.cast_signed(),
                Some(screen.0),
                self.display.x,
                self.display.y,
                SRCCOPY | CAPTUREBLT,
            )
        }
        .map_err(|e| Error::Lost(format!("copying the screen: {}", e.message())))?;
        let bytes = self.canvas.bytes();
        if self.last.as_ref().is_none_or(|l| l.data != bytes) {
            let bitmap = Arc::new(Bitmap {
                width,
                height,
                data: bytes.to_vec(),
            });
            self.last = Some(bitmap.clone());
            change.picture = Some(Picture {
                width,
                height,
                changed_us,
                captured_us: now_us(),
                pixels: Pixels::Memory(bitmap),
            });
        }
        self.look_at_cursor(&mut change);
        Ok(change)
    }
}
