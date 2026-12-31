// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The window of a panel: no frame, above all others, and never with the
//! keyboard. It is on the desktop that has the input, which is another one
//! while somebody signs in or unlocks the screen.

use std::{cell::RefCell, sync::Once};

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, ClientToScreen, DIB_RGB_COLORS,
            EndPaint, GetMonitorInfoW, HMONITOR, InvalidateRect, MONITOR_DEFAULTTONEAREST,
            MONITORINFO, MonitorFromPoint, PAINTSTRUCT, SetDIBitsToDevice,
        },
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            Input::KeyboardAndMouse::{ReleaseCapture, SetCapture},
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos,
                HWND_TOPMOST, IDC_ARROW, IsWindow, LoadCursorW, MA_NOACTIVATE, MSG, PM_REMOVE,
                PeekMessageW, RegisterClassW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE,
                SWP_NOSIZE, SetWindowPos, ShowWindow, WM_CLOSE, WM_ERASEBKGND, WM_LBUTTONDOWN,
                WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_PAINT, WNDCLASSW,
                WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
            },
        },
    },
    core::w,
};

use super::failed;
use crate::{
    Bitmap, Error,
    panel::{Area, Mouse},
};

/// What the window of this thread shows, and what the mouse did to it.
#[derive(Default)]
struct View {
    picture: Option<Bitmap>,
    events: Vec<Mouse>,
    is_held: bool,
}

thread_local! {
    static VIEW: RefCell<View> = RefCell::default();
}

pub struct Window {
    handle: HWND,
}

fn about(monitor: HMONITOR) -> (Area, f32) {
    let mut info = MONITORINFO {
        cbSize: u32::try_from(size_of::<MONITORINFO>()).unwrap_or(0),
        ..MONITORINFO::default()
    };
    let (mut across, mut down) = (96, 96);
    // SAFETY: all three are live, and the structure says how large it is. What
    // fails leaves what was there.
    unsafe {
        let _ = GetMonitorInfoW(monitor, &raw mut info);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &raw mut across, &raw mut down);
    }
    let r = info.rcWork;
    let area = Area {
        x: r.left,
        y: r.top,
        width: r.right - r.left,
        height: r.bottom - r.top,
    };
    let dpi = u16::try_from(across).unwrap_or(96);
    (area, f32::from(dpi) / 96.0)
}

impl Window {
    /// Has this thread follow the input, which only works without a window.
    pub fn prepare() -> Result<(), Error> {
        service::desktop::follow()
            .map(drop)
            .map_err(|e| Error::Lost(e.to_string()))
    }

    /// The part of the monitor with the mouse that has room, and its scale.
    pub fn screen() -> Result<(Area, f32), Error> {
        let mut mouse = POINT::default();
        // SAFETY: writes a live structure.
        let _ = unsafe { GetCursorPos(&raw mut mouse) };
        Self::screen_at(mouse.x, mouse.y)
    }

    pub fn screen_at(x: i32, y: i32) -> Result<(Area, f32), Error> {
        // SAFETY: takes numbers.
        let monitor = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) };
        match about(monitor) {
            (area, scale) if area.width > 0 => Ok((area, scale)),
            _ => Err(Error::Lost("there is no monitor".into())),
        }
    }

    pub fn open(at: Area, picture: Bitmap) -> Result<Self, Error> {
        static CLASS: Once = Once::new();
        let class = w!("OutpostPanel");
        VIEW.set(View {
            picture: Some(picture),
            ..View::default()
        });
        // SAFETY: the class's name and cursor are static, and the procedure is
        // the one below.
        let handle = unsafe {
            CLASS.call_once(|| {
                RegisterClassW(&WNDCLASSW {
                    lpfnWndProc: Some(procedure),
                    hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                    lpszClassName: class,
                    ..WNDCLASSW::default()
                });
            });
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class,
                w!("Outpost"),
                WS_POPUP,
                at.x,
                at.y,
                at.width,
                at.height,
                None,
                None,
                None,
                None,
            )
        }
        .map_err(failed("a window"))?;
        // SAFETY: plain calls on the window that was just made.
        unsafe {
            let _ = ShowWindow(handle, SW_SHOWNOACTIVATE);
        }
        Ok(Self { handle })
    }

    pub fn show(&mut self, at: Area, picture: Bitmap) -> Result<(), Error> {
        VIEW.with_borrow_mut(|v| v.picture = Some(picture));
        self.place(at);
        // SAFETY: the window is this thread's.
        let _ = unsafe { InvalidateRect(Some(self.handle), None, false) };
        Ok(())
    }

    pub fn place(&mut self, at: Area) {
        // SAFETY: plain call on a window of this thread.
        let _ = unsafe {
            SetWindowPos(
                self.handle,
                None,
                at.x,
                at.y,
                at.width,
                at.height,
                SWP_NOACTIVATE | windows::Win32::UI::WindowsAndMessaging::SWP_NOZORDER,
            )
        };
    }

    pub fn raise(&mut self) {
        // SAFETY: as above.
        let _ = unsafe {
            SetWindowPos(
                self.handle,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
            )
        };
    }

    /// What the mouse did since it was asked last.
    pub fn events(&mut self) -> Vec<Mouse> {
        let mut message = MSG::default();
        // SAFETY: the structure is live; the messages are this thread's.
        unsafe {
            while PeekMessageW(&raw mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&raw const message);
            }
        }
        VIEW.with_borrow_mut(|v| std::mem::take(&mut v.events))
    }

    /// Whether nobody sees it any more, as people are on another desktop now.
    pub fn is_lost(&self) -> bool {
        // SAFETY: only looks whether there is such a window.
        let there = unsafe { IsWindow(Some(self.handle)) }.as_bool();
        !there || service::desktop::has_moved().unwrap_or(false)
    }

    pub fn close(&mut self) {
        // SAFETY: this thread made it; one that is gone is an error.
        let _ = unsafe { DestroyWindow(self.handle) };
    }

    #[cfg(test)]
    pub fn number(&self) -> isize {
        self.handle.0 as isize
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        self.close();
    }
}

fn paint(window: HWND) {
    let mut painted = PAINTSTRUCT::default();
    VIEW.with_borrow(|view| {
        // SAFETY: the window is this thread's; painting begins and ends once.
        // The picture has as many rows of that length as is said: it is a
        // `Bitmap` that was drawn here.
        unsafe {
            let to = BeginPaint(window, &raw mut painted);
            if let Some(p) = &view.picture {
                let (w, h) = (p.width.cast_signed(), p.height.cast_signed());
                let info = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: u32::try_from(size_of::<BITMAPINFOHEADER>()).unwrap_or(0),
                        biWidth: w,
                        // From the top.
                        biHeight: -h,
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..BITMAPINFOHEADER::default()
                    },
                    ..BITMAPINFO::default()
                };
                SetDIBitsToDevice(
                    to,
                    0,
                    0,
                    p.width,
                    p.height,
                    0,
                    0,
                    0,
                    p.height,
                    p.data.as_ptr().cast(),
                    &raw const info,
                    DIB_RGB_COLORS,
                );
            }
            let _ = EndPaint(window, &raw const painted);
        }
    });
}

/// Where the mouse is, from what the message says: on the screen.
fn at(window: HWND, long: LPARAM) -> POINT {
    let [a, b, c, d, ..] = long.0.to_le_bytes();
    let (x, y) = (i16::from_le_bytes([a, b]), i16::from_le_bytes([c, d]));
    let mut point = POINT {
        x: x.into(),
        y: y.into(),
    };
    // SAFETY: the window is alive: it gets this message. The point is live.
    let _ = unsafe { ClientToScreen(window, &raw mut point) };
    point
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wide: WPARAM,
    long: LPARAM,
) -> LRESULT {
    match message {
        WM_PAINT => paint(window),
        // All of it is painted anyway.
        WM_ERASEBKGND => return LRESULT(1),
        // Nobody closes it.
        WM_CLOSE => {}
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_LBUTTONDOWN => {
            let p = at(window, long);
            VIEW.with_borrow_mut(|v| {
                v.is_held = true;
                v.events.push(Mouse::Down(p.x, p.y));
            });
            // SAFETY: the window is this thread's.
            unsafe { SetCapture(window) };
        }
        WM_MOUSEMOVE => {
            let p = at(window, long);
            VIEW.with_borrow_mut(|v| {
                if v.is_held {
                    v.events.push(Mouse::Moved(p.x, p.y));
                }
            });
        }
        WM_LBUTTONUP => {
            let p = at(window, long);
            VIEW.with_borrow_mut(|v| {
                v.is_held = false;
                v.events.push(Mouse::Up(p.x, p.y));
            });
            // SAFETY: takes nothing.
            let _ = unsafe { ReleaseCapture() };
        }
        // SAFETY: just what Windows passed.
        _ => return unsafe { DefWindowProcW(window, message, wide, long) },
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use windows::Win32::Foundation::RECT;

    use super::*;

    /// A small window for a moment, clicked by what Windows would tell it: the
    /// mouse stays where it is.
    #[test]
    fn it_is_shown_moved_and_clicked() {
        super::super::prepare();
        // Another desktop than one's own is only for the system.
        let _ = Window::prepare();
        let (screen, scale) = Window::screen().unwrap();
        assert!(scale >= 1.0 && screen.width > 0);
        let at = Area {
            x: screen.x,
            y: screen.y,
            width: 60,
            height: 30,
        };
        let mut window = Window::open(at, Bitmap::new(60, 30)).unwrap();
        assert!(!window.is_lost());
        window.raise();
        let handle = HWND(window.number() as *mut _);
        let place = LPARAM(20 | (10 << 16));
        for (message, wide) in [
            // Not held, so it says nothing.
            (WM_MOUSEMOVE, 0),
            (WM_LBUTTONDOWN, 1),
            (WM_LBUTTONUP, 0),
            (WM_CLOSE, 0),
        ] {
            // SAFETY: a message with numbers to a window of this thread.
            unsafe {
                windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                    handle,
                    message,
                    Some(WPARAM(wide)),
                    Some(place),
                );
            }
        }
        let (x, y) = (screen.x + 20, screen.y + 10);
        assert_eq!(window.events(), [Mouse::Down(x, y), Mouse::Up(x, y)]);
        let moved = Area { x: at.x + 5, ..at };
        window.show(moved, Bitmap::new(60, 30)).unwrap();
        let mut is = RECT::default();
        // SAFETY: the window is there and the structure live.
        unsafe {
            windows::Win32::UI::WindowsAndMessaging::GetWindowRect(handle, &raw mut is).unwrap();
        }
        assert_eq!((is.left, is.top), (moved.x, moved.y));
        window.close();
        assert!(window.is_lost());
    }
}
