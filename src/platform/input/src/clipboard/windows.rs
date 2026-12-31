// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Windows' clipboard. It belongs to windows, so one that nobody sees listens.

#![allow(unsafe_code)]

use std::{
    io,
    ptr::{null, null_mut},
    sync::mpsc,
    thread,
    time::Duration,
};

use windows_sys::{
    Win32::{
        Foundation::{GlobalFree, HWND},
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, GetDC, GetDIBits, ReleaseDC,
        },
        System::{
            DataExchange::{
                AddClipboardFormatListener, CloseClipboard, EmptyClipboard, GetClipboardData,
                GetClipboardOwner, IsClipboardFormatAvailable, OpenClipboard,
                RegisterClipboardFormatW, SetClipboardData,
            },
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
        },
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
            HWND_MESSAGE, MSG, PostMessageW, RegisterClassW, WM_APP, WM_CLIPBOARDUPDATE, WNDCLASSW,
        },
    },
    core::PCWSTR,
    w,
};

use capture::Bitmap;

use super::{Clipboard, Copied, Hear, MOST, MOST_PICTURE, Put};
use crate::Error;

/// `CF_UNICODETEXT`.
const TEXT: u32 = 13;
/// `CF_BITMAP` and `CF_DIB`: Windows makes each of the other.
const BITMAP: u32 = 2;
const DIB: u32 = 8;
/// There is something to put, or, if there is not, this is the end.
const WAKE: u32 = WM_APP;

const SETTLES: Duration = Duration::from_millis(50);

fn failed(what: &str) -> Error {
    Error(format!("{what}: {}", io::Error::last_os_error()))
}

/// The clipboard, open: nobody else has it meanwhile.
struct Open;

impl Open {
    fn by(window: HWND) -> Result<Self, Error> {
        for attempt in 1.. {
            // SAFETY: the window is this thread's own, or none.
            if unsafe { OpenClipboard(window) } != 0 {
                return Ok(Self);
            }
            // Others have it for moments only.
            if attempt == 20 {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        Err(failed("another program has the clipboard"))
    }

    /// The text on it; `None` if there is none.
    fn text(&self) -> Option<Copied> {
        // SAFETY: the clipboard is open, so what it gives is there until it is
        // closed, which it is not while `self` is borrowed. It is only read
        // while it is locked, within the size Windows says it has.
        let units = unsafe {
            let handle = GetClipboardData(TEXT);
            if handle.is_null() {
                return None;
            }
            let data = GlobalLock(handle).cast::<u16>();
            if data.is_null() {
                return None;
            }
            let all = std::slice::from_raw_parts(data, GlobalSize(handle) / 2);
            let end = all.iter().position(|u| *u == 0).unwrap_or(all.len());
            // Every unit is at least one byte.
            let units = (end <= MOST).then(|| all[..end].to_vec());
            GlobalUnlock(handle);
            units
        };
        let text = units.map(|u| String::from_utf16_lossy(&u));
        Some(match text {
            Some(text) if text.len() <= MOST => Copied::Text(text),
            _ => Copied::TooLarge,
        })
    }

    /// What is there in this format, no more than `most` bytes of it; empty if
    /// there is more.
    fn bytes(&self, format: u32, most: usize) -> Option<Vec<u8>> {
        // SAFETY: as in `text`.
        unsafe {
            let handle = GetClipboardData(format);
            if handle.is_null() {
                return None;
            }
            let data = GlobalLock(handle).cast::<u8>();
            if data.is_null() {
                return None;
            }
            let size = GlobalSize(handle);
            let bytes = if size > most {
                Vec::new()
            } else {
                std::slice::from_raw_parts(data, size).to_vec()
            };
            GlobalUnlock(handle);
            Some(bytes)
        }
    }

    /// The picture on it; `None` if there is none that can be read.
    fn picture(&self) -> Option<Copied> {
        // As programs that know better have put it there.
        if let Some(png) = self.bytes(png_format(), MOST_PICTURE) {
            if png.is_empty() {
                return Some(Copied::PictureTooLarge);
            }
            if let Some(png) = trimmed(png) {
                return Some(Copied::Picture(png));
            }
        }
        let png = self.bitmap()?.to_png().ok()?;
        Some(if png.len() > MOST_PICTURE {
            Copied::PictureTooLarge
        } else {
            Copied::Picture(png)
        })
    }

    fn bitmap(&self) -> Option<Bitmap> {
        // SAFETY: the clipboard's own bitmap is only read, while it is open;
        // the buffer is as large as the picture it is told to write there.
        unsafe {
            let handle = GetClipboardData(BITMAP);
            let mut about = BITMAPINFO::default();
            about.bmiHeader.biSize = u32::try_from(size_of::<BITMAPINFOHEADER>()).ok()?;
            if handle.is_null() {
                return None;
            }
            let screen = GetDC(null_mut());
            // First how large it is, then what it shows.
            let asked = GetDIBits(
                screen,
                handle,
                0,
                0,
                null_mut(),
                &raw mut about,
                DIB_RGB_COLORS,
            );
            let (width, height) = (about.bmiHeader.biWidth, about.bmiHeader.biHeight.abs());
            let fits = i64::from(width) * i64::from(height) <= 100_000_000;
            let mut read = None;
            if asked != 0 && width > 0 && height > 0 && fits {
                let size = (width.cast_unsigned(), height.cast_unsigned());
                let mut bitmap = Bitmap::new(size.0, size.1);
                about = BITMAPINFO {
                    bmiHeader: described(width, -height),
                    ..BITMAPINFO::default()
                };
                let lines = GetDIBits(
                    screen,
                    handle,
                    0,
                    size.1,
                    bitmap.data.as_mut_ptr().cast(),
                    &raw mut about,
                    DIB_RGB_COLORS,
                );
                read = (lines == height).then_some(bitmap);
            }
            ReleaseDC(null_mut(), screen);
            read
        }
    }

    /// Whether whoever copied it does not want it kept: password managers mark
    /// what they put there.
    fn is_secret(&self) -> bool {
        let format = |name: PCWSTR| {
            // SAFETY: the names are static texts that end with a zero.
            unsafe { RegisterClipboardFormatW(name) }
        };
        let has = |name| {
            // SAFETY: takes a number.
            unsafe { IsClipboardFormatAvailable(format(name)) != 0 }
        };
        let is_no = |name| {
            // SAFETY: as in `text`; read only if it is large enough.
            unsafe {
                let handle = GetClipboardData(format(name));
                if handle.is_null() || GlobalSize(handle) < 4 {
                    return false;
                }
                let data = GlobalLock(handle).cast::<u32>();
                if data.is_null() {
                    return false;
                }
                let no = data.read_unaligned() == 0;
                GlobalUnlock(handle);
                no
            }
        };
        has(w!("ExcludeClipboardContentFromMonitorProcessing"))
            || has(w!("Clipboard Viewer Ignore"))
            || is_no(w!("CanIncludeInClipboardHistory"))
            || is_no(w!("CanUploadToCloudClipboard"))
    }

    fn put_text(&self, text: &str) -> Result<(), Error> {
        let units = text.encode_utf16().chain([0]);
        let bytes: Vec<u8> = units.flat_map(u16::to_le_bytes).collect();
        self.empty()?;
        self.add(TEXT, &bytes)
    }

    /// As it is, and as programs know it that do not read PNG.
    fn put_picture(&self, png: &[u8], bitmap: &Bitmap) -> Result<(), Error> {
        let (Ok(width), Ok(height)) = (i32::try_from(bitmap.width), i32::try_from(bitmap.height))
        else {
            return Err(Error("the picture is too large".into()));
        };
        let head = described(width, height);
        let size = size_of::<BITMAPINFOHEADER>();
        let mut dib = Vec::with_capacity(size + bitmap.data.len());
        // SAFETY: a live structure of numbers without gaps, read as bytes.
        dib.extend(unsafe { std::slice::from_raw_parts((&raw const head).cast::<u8>(), size) });
        // From the bottom up.
        for row in bitmap.data.chunks_exact(bitmap.row()).rev() {
            dib.extend_from_slice(row);
        }
        self.empty()?;
        self.add(png_format(), png)?;
        self.add(DIB, &dib)
    }

    fn empty(&self) -> Result<(), Error> {
        // SAFETY: the clipboard is open.
        if unsafe { EmptyClipboard() } == 0 {
            return Err(failed("the clipboard does not take it"));
        }
        Ok(())
    }

    fn add(&self, format: u32, bytes: &[u8]) -> Result<(), Error> {
        // SAFETY: the memory is as large as what is copied into it while it is
        // locked. Windows has it once it was taken; otherwise it is freed.
        unsafe {
            let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
            if memory.is_null() {
                return Err(failed("no memory for the clipboard"));
            }
            let data = GlobalLock(memory).cast::<u8>();
            if data.is_null() {
                GlobalFree(memory);
                return Err(failed("no memory for the clipboard"));
            }
            data.copy_from_nonoverlapping(bytes.as_ptr(), bytes.len());
            GlobalUnlock(memory);
            if SetClipboardData(format, memory).is_null() {
                let e = failed("the clipboard does not take it");
                GlobalFree(memory);
                return Err(e);
            }
        }
        Ok(())
    }
}

/// What programs call it that put a PNG on the clipboard.
fn png_format() -> u32 {
    // SAFETY: a static text that ends with a zero.
    unsafe { RegisterClipboardFormatW(w!("PNG")) }
}

/// Memory is given out in larger pieces: only what belongs to the picture, if
/// it is one.
fn trimmed(mut png: Vec<u8>) -> Option<Vec<u8>> {
    const END: &[u8] = b"IEND\xae\x42\x60\x82";
    let end = png.windows(END.len()).rposition(|w| w == END)?;
    png.truncate(end + END.len());
    png.starts_with(b"\x89PNG").then_some(png)
}

/// 32 bits for each pixel, from the bottom up unless the height is below 0.
fn described(width: i32, height: i32) -> BITMAPINFOHEADER {
    BITMAPINFOHEADER {
        biSize: u32::try_from(size_of::<BITMAPINFOHEADER>()).unwrap_or(0),
        biWidth: width,
        biHeight: height,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        ..BITMAPINFOHEADER::default()
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: it was opened by this thread.
        unsafe { CloseClipboard() };
    }
}

/// The text on the clipboard now, whatever it is marked as: somebody asks for
/// it by hand. `None` if there is none.
fn text() -> Result<Option<Copied>, Error> {
    Ok(Open::by(null_mut())?.text())
}

struct Listener {
    window: usize,
    puts: Option<mpsc::Sender<Put>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Listener {
    fn wake(&self) {
        // SAFETY: posting to a window that is gone does nothing.
        unsafe { PostMessageW(self.window as HWND, WAKE, 0, 0) };
    }
}

/// With the line ends that Windows' programs expect: others have a line feed
/// alone.
fn with_returns(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

impl Clipboard for Listener {
    fn read(&self) -> Result<Option<Copied>, Error> {
        text()
    }

    fn put(&self, what: Put) {
        let what = match what {
            Put::Text(text) => Put::Text(with_returns(&text)),
            picture @ Put::Picture(_) => picture,
        };
        if let Some(puts) = &self.puts {
            let _ = puts.send(what);
        }
        self.wake();
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        drop(self.puts.take());
        self.wake();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// A window that only listens, on the thread that asks.
fn window() -> Result<HWND, Error> {
    let class = WNDCLASSW {
        lpfnWndProc: Some(DefWindowProcW),
        lpszClassName: w!("OutpostClipboard"),
        ..WNDCLASSW::default()
    };
    // SAFETY: the class and all texts are static, the procedure is the
    // system's own; the window is destroyed if it cannot listen.
    unsafe {
        // The second time it is there already.
        RegisterClassW(&raw const class);
        let window = CreateWindowExW(
            0,
            class.lpszClassName,
            class.lpszClassName,
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            null_mut(),
            null_mut(),
            null(),
        );
        if window.is_null() {
            return Err(failed("no window for the clipboard"));
        }
        if AddClipboardFormatListener(window) == 0 {
            let e = failed("the clipboard cannot be listened to");
            DestroyWindow(window);
            return Err(e);
        }
        Ok(window)
    }
}

/// What was copied just now, if it is to be passed on.
fn copied(window: HWND) -> Option<Copied> {
    // SAFETY: only asks.
    if unsafe { GetClipboardOwner() } == window {
        return None;
    }
    // If it cannot be opened, whoever has it is about to change it.
    let open = Open::by(window).ok()?;
    if open.is_secret() {
        return None;
    }
    let text = open.text().filter(|c| *c != Copied::Text(String::new()));
    text.or_else(|| open.picture())
}

/// Where both sides are one computer they would go on forever, so what is there
/// already is not put there again.
fn put(window: HWND, what: Put) -> Result<(), Error> {
    match what {
        Put::Text(new) => {
            let open = Open::by(window)?;
            let text = Copied::Text(new.clone());
            if open.text().as_ref() == Some(&text) {
                return Ok(());
            }
            open.put_text(&new)
        }
        Put::Picture(png) => {
            // While others may still have the clipboard.
            let bitmap = Bitmap::from_png(&png).map_err(|e| Error(e.to_string()))?;
            let open = Open::by(window)?;
            let there = open.bytes(png_format(), MOST_PICTURE).and_then(trimmed);
            if there.as_ref() == Some(&png) {
                return Ok(());
            }
            open.put_picture(&png, &bitmap)
        }
    }
}

/// Listens to the clipboard from now on.
pub fn open(hear: Hear) -> Result<Box<dyn Clipboard>, Error> {
    let (puts, to_put) = mpsc::channel::<Put>();
    let (say, said) = mpsc::channel();
    let thread = thread::spawn(move || {
        let window = match window() {
            Ok(window) => window,
            Err(e) => {
                let _ = say.send(Err(e));
                return;
            }
        };
        let _ = say.send(Ok(window as usize));
        let mut message = MSG::default();
        // SAFETY: the structure is live, the messages are this thread's.
        while unsafe { GetMessageW(&raw mut message, null_mut(), 0, 0) } > 0 {
            match message.message {
                WM_CLIPBOARDUPDATE => {
                    // Whoever put it there may not be done: many open the
                    // clipboard again at once, to leave it there for good.
                    thread::sleep(SETTLES);
                    if let Some(copied) = copied(window) {
                        hear(copied);
                    }
                }
                WAKE => loop {
                    match to_put.try_recv() {
                        Ok(what) => {
                            if let Err(e) = put(window, what) {
                                hear(Copied::Failed(e.0));
                            }
                        }
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => {
                            // SAFETY: this thread made it.
                            unsafe { DestroyWindow(window) };
                            return;
                        }
                    }
                },
                // SAFETY: as it was received.
                _ => unsafe {
                    DispatchMessageW(&raw const message);
                },
            }
        }
    });
    let window = said
        .recv()
        .unwrap_or_else(|_| Err(Error("the clipboard's thread ended".into())))?;
    Ok(Box::new(Listener {
        window,
        puts: Some(puts),
        thread: Some(thread),
    }))
}
