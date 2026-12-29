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

use super::{Clipboard, Copied, Hear, MOST};
use crate::Error;

/// `CF_UNICODETEXT`.
const TEXT: u32 = 13;
/// There is something to put, or, if there is not, this is the end.
const WAKE: u32 = WM_APP;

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

    fn put(&self, text: &str) -> Result<(), Error> {
        let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
        // SAFETY: the memory is as large as what is copied into it while it is
        // locked. Windows has it once it was taken; otherwise it is freed.
        unsafe {
            let memory = GlobalAlloc(GMEM_MOVEABLE, units.len() * 2);
            if memory.is_null() {
                return Err(failed("no memory for the clipboard"));
            }
            let data = GlobalLock(memory).cast::<u16>();
            if data.is_null() {
                GlobalFree(memory);
                return Err(failed("no memory for the clipboard"));
            }
            data.copy_from_nonoverlapping(units.as_ptr(), units.len());
            GlobalUnlock(memory);
            if EmptyClipboard() == 0 || SetClipboardData(TEXT, memory).is_null() {
                let e = failed("the clipboard does not take it");
                GlobalFree(memory);
                return Err(e);
            }
        }
        Ok(())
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
pub fn text() -> Result<Option<Copied>, Error> {
    Ok(Open::by(null_mut())?.text())
}

struct Listener {
    window: usize,
    puts: Option<mpsc::Sender<String>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Listener {
    fn wake(&self) {
        // SAFETY: posting to a window that is gone does nothing.
        unsafe { PostMessageW(self.window as HWND, WAKE, 0, 0) };
    }
}

impl Clipboard for Listener {
    fn put(&self, text: String) {
        if let Some(puts) = &self.puts {
            let _ = puts.send(text);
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
    open.text().filter(|c| *c != Copied::Text(String::new()))
}

fn put(window: HWND, text: String) -> Result<(), Error> {
    let open = Open::by(window)?;
    let text = Copied::Text(text);
    // Where both sides are one computer they would go on forever.
    match &text {
        Copied::Text(new) if open.text().as_ref() != Some(&text) => open.put(new),
        _ => Ok(()),
    }
}

/// Listens to the clipboard from now on.
pub fn open(hear: Hear) -> Result<Box<dyn Clipboard>, Error> {
    let (puts, to_put) = mpsc::channel::<String>();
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
                    if let Some(copied) = copied(window) {
                        hear(copied);
                    }
                }
                WAKE => loop {
                    match to_put.try_recv() {
                        Ok(text) => {
                            if let Err(e) = put(window, text) {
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
