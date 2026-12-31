// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A window on a device that shows the technician's own screen. Whoever is
//! there moves it, sizes it and closes it; it takes no other input.

use std::{
    cell::RefCell,
    sync::{Arc, Mutex, Once, PoisonError, mpsc},
    thread,
};

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLACK_BRUSH, BeginPaint, DIB_RGB_COLORS,
            EndPaint, FillRect, GetMonitorInfoW, GetStockObject, HALFTONE, HBRUSH, HDC,
            InvalidateRect, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, PAINTSTRUCT,
            SRCCOPY, SetBrushOrgEx, SetStretchBltMode, StretchDIBits,
        },
        System::StationsAndDesktops::{
            CloseDesktop, DESKTOP_ACCESS_FLAGS, DESKTOP_CONTROL_FLAGS, HDESK, OpenDesktopW,
            SetThreadDesktop,
        },
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect,
            GetCursorPos, GetMessageW, IDC_ARROW, LoadCursorW, MSG, PostMessageW, PostQuitMessage,
            RegisterClassW, SW_SHOWNOACTIVATE, ShowWindow, TranslateMessage, WM_APP, WM_CLOSE,
            WM_DESTROY, WM_ERASEBKGND, WM_PAINT, WNDCLASSW, WS_OVERLAPPEDWINDOW,
        },
    },
    core::{HSTRING, w},
};

use super::failed;
use crate::{Bitmap, Error};

/// Everything a desktop allows.
const GENERIC_ALL: u32 = 0x1000_0000;
/// There is a new picture.
const SHOW: u32 = WM_APP;
/// The window is not needed any more.
const END: u32 = WM_APP + 1;

type Newest = Arc<Mutex<Option<Arc<Bitmap>>>>;

/// The window, for as long as this is there.
pub struct Board {
    window: isize,
    newest: Newest,
    thread: Option<thread::JoinHandle<()>>,
}

impl Board {
    /// Opens it on the desktop people work on, without taking the input from
    /// what they do. `closed` is told once if one of them closes it.
    pub fn open(title: &str, closed: impl FnOnce() + Send + 'static) -> Result<Self, Error> {
        Self::at(place, title, closed)
    }

    fn at(
        place: fn() -> RECT,
        title: &str,
        closed: impl FnOnce() + Send + 'static,
    ) -> Result<Self, Error> {
        let title = HSTRING::from(title.replace(char::is_control, " "));
        let newest = Newest::default();
        let shows = newest.clone();
        let (say, said) = mpsc::channel();
        let thread = thread::spawn(move || {
            let desktop = Desktop::enter();
            let made = desktop.and_then(|desktop| Ok((make(&title, &place())?, desktop)));
            let (window, _desktop) = match made {
                Ok(made) => made,
                Err(e) => {
                    let _ = say.send(Err(e));
                    return;
                }
            };
            VIEW.set(Some(View {
                newest: shows,
                closed: Some(Box::new(closed)),
            }));
            let _ = say.send(Ok(window.0 as isize));
            // SAFETY: plain calls on the window that was just made.
            unsafe {
                let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
            }
            let mut message = MSG::default();
            // SAFETY: the structure is live; the messages are this thread's.
            unsafe {
                while GetMessageW(&raw mut message, None, 0, 0).0 > 0 {
                    let _ = TranslateMessage(&raw const message);
                    DispatchMessageW(&raw const message);
                }
            }
            VIEW.set(None);
        });
        match said.recv() {
            Ok(Ok(window)) => Ok(Self {
                window,
                newest,
                thread: Some(thread),
            }),
            Ok(Err(e)) => Err(e),
            Err(_) => Err(Error::Failed("the window has ended".into())),
        }
    }

    /// Shows a picture, as large as the window has room for.
    pub fn show(&self, picture: Arc<Bitmap>) {
        *self.newest.lock().unwrap_or_else(PoisonError::into_inner) = Some(picture);
        self.post(SHOW);
    }

    fn post(&self, message: u32) {
        let window = HWND(self.window as *mut _);
        // SAFETY: only posts a number to the window, if it is still there.
        let _ = unsafe { PostMessageW(Some(window), message, WPARAM(0), LPARAM(0)) };
    }
}

impl Drop for Board {
    fn drop(&mut self) {
        self.post(END);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The desktop people work on, which is there behind the one they sign in on.
struct Desktop(HDESK);

impl Desktop {
    /// Moves this thread there, which must have no windows yet.
    fn enter() -> Result<Self, Error> {
        // SAFETY: the name is static; the handle is open when it is set, and
        // stays so until the thread's windows are gone.
        unsafe {
            let desktop = OpenDesktopW(
                w!("Default"),
                DESKTOP_CONTROL_FLAGS(0),
                false,
                DESKTOP_ACCESS_FLAGS(GENERIC_ALL).0,
            )
            .map_err(failed("the desktop"))?;
            let desktop = Self(desktop);
            SetThreadDesktop(desktop.0).map_err(failed("the desktop"))?;
            Ok(desktop)
        }
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        // SAFETY: it was opened, and is closed once. While the thread is on it
        // this fails, which leaves it open until the process ends.
        let _ = unsafe { CloseDesktop(self.0) };
    }
}

/// What the window of a thread shows, and who wants to know that it closes.
struct View {
    newest: Newest,
    closed: Option<Box<dyn FnOnce()>>,
}

thread_local! {
    static VIEW: RefCell<Option<View>> = const { RefCell::new(None) };
}

/// Two thirds of the monitor that has the mouse, in its middle.
fn place() -> RECT {
    let (mut mouse, mut info) = (POINT::default(), MONITORINFO::default());
    info.cbSize = u32::try_from(size_of::<MONITORINFO>()).unwrap_or(0);
    // SAFETY: both write live structures, of which one says how large it is.
    // What fails leaves zeros, which the smallest size below makes good.
    unsafe {
        let _ = GetCursorPos(&raw mut mouse);
        let monitor = MonitorFromPoint(mouse, MONITOR_DEFAULTTOPRIMARY);
        let _ = GetMonitorInfoW(monitor, &raw mut info);
    }
    let area = info.rcWork;
    let (width, height) = (area.right - area.left, area.bottom - area.top);
    let (w, h) = ((width * 2 / 3).max(320), (height * 2 / 3).max(240));
    let (x, y) = (area.left + (width - w) / 2, area.top + (height - h) / 2);
    RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

fn make(title: &HSTRING, at: &RECT) -> Result<HWND, Error> {
    static CLASS: Once = Once::new();
    let class = w!("OutpostSharedScreen");
    // SAFETY: the class's name and cursor are static, and the title is alive
    // during the call.
    unsafe {
        CLASS.call_once(|| {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: class,
                ..WNDCLASSW::default()
            });
        });
        CreateWindowExW(
            Default::default(),
            class,
            title,
            WS_OVERLAPPEDWINDOW,
            at.left,
            at.top,
            at.right - at.left,
            at.bottom - at.top,
            None,
            None,
            None,
            None,
        )
    }
    .map_err(failed("a window"))
}

/// Where a picture goes in a window: all of it, as large as fits, in the
/// middle.
fn fitted(picture: (i32, i32), window: (i32, i32)) -> RECT {
    let (pw, ph) = (i64::from(picture.0.max(1)), i64::from(picture.1.max(1)));
    let (ww, wh) = (i64::from(window.0), i64::from(window.1));
    let (w, h) = if ww * ph <= wh * pw {
        (ww, ww * ph / pw)
    } else {
        (wh * pw / ph, wh)
    };
    let whole = |v: i64| i32::try_from(v).unwrap_or(0);
    let (x, y) = (whole((ww - w) / 2), whole((wh - h) / 2));
    RECT {
        left: x,
        top: y,
        right: x + whole(w),
        bottom: y + whole(h),
    }
}

/// Draws the picture and black around it.
fn draw(to: HDC, window: &RECT, picture: Option<&Bitmap>) {
    let (width, height) = (window.right, window.bottom);
    let side = |v: u32| i32::try_from(v).unwrap_or(0);
    let size = picture.map(|p| (side(p.width), side(p.height)));
    let at = size.map_or_else(RECT::default, |s| fitted(s, (width, height)));
    let around = [
        (0, 0, width, at.top),
        (0, at.bottom, width, height),
        (0, at.top, at.left, at.bottom),
        (at.right, at.top, width, at.bottom),
    ];
    for (left, top, right, bottom) in around {
        let bar = RECT {
            left,
            top,
            right,
            bottom,
        };
        // SAFETY: the brush is one of the system's, and the rectangle is live.
        unsafe { FillRect(to, &raw const bar, HBRUSH(GetStockObject(BLACK_BRUSH).0)) };
    }
    let Some((picture, (w, h))) = picture.zip(size) else {
        return;
    };
    if picture.data.len() < picture.row() * picture.height as usize {
        return;
    }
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
    // SAFETY: the picture has as many rows of that length as is said, which
    // was just looked at, and the structure is live.
    unsafe {
        SetStretchBltMode(to, HALFTONE);
        let _ = SetBrushOrgEx(to, 0, 0, None);
        StretchDIBits(
            to,
            at.left,
            at.top,
            at.right - at.left,
            at.bottom - at.top,
            0,
            0,
            w,
            h,
            Some(picture.data.as_ptr().cast()),
            &raw const info,
            DIB_RGB_COLORS,
            SRCCOPY,
        );
    }
}

fn paint(window: HWND) {
    let mut client = RECT::default();
    let mut painted = PAINTSTRUCT::default();
    let newest = VIEW.with_borrow(|v| v.as_ref().map(|v| v.newest.clone()));
    let newest = newest.and_then(|n| n.lock().unwrap_or_else(PoisonError::into_inner).clone());
    // SAFETY: the window is this thread's; painting begins and ends once, and
    // both structures are live.
    unsafe {
        let to = BeginPaint(window, &raw mut painted);
        if GetClientRect(window, &raw mut client).is_ok() {
            draw(to, &client, newest.as_deref());
        }
        let _ = EndPaint(window, &raw const painted);
    }
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wide: WPARAM,
    long: LPARAM,
) -> LRESULT {
    match message {
        SHOW => {
            // SAFETY: the window is alive: it gets this message.
            let _ = unsafe { InvalidateRect(Some(window), None, false) };
        }
        // All of it is painted anyway.
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => paint(window),
        WM_CLOSE | END => {
            let mut closed = VIEW.with_borrow_mut(|v| v.as_mut().and_then(|v| v.closed.take()));
            // SAFETY: the window is this thread's and still there.
            let _ = unsafe { DestroyWindow(window) };
            if message == WM_CLOSE
                && let Some(closed) = closed.take()
            {
                closed();
            }
        }
        // SAFETY: takes a number.
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        // SAFETY: just what Windows passed.
        _ => return unsafe { DefWindowProcW(window, message, wide, long) },
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::time::{Duration, Instant};

    use super::*;
    use crate::{Shared, open_shared};

    /// A small window for a moment, which takes nothing from whoever works
    /// here.
    #[test]
    fn it_shows_the_picture_and_says_when_it_is_closed() {
        super::super::prepare();
        if crate::cannot_share().is_some() {
            return;
        }
        let corner = || RECT {
            left: 0,
            top: 0,
            right: 320,
            bottom: 240,
        };
        let (say, closed) = mpsc::channel();
        let board = Board::at(corner, "One\nshows", move || say.send(()).unwrap()).unwrap();
        let mut picture = Bitmap::new(64, 64);
        for pixel in picture.data.as_chunks_mut::<4>().0 {
            *pixel = [10, 200, 90, 0];
        }
        board.show(Arc::new(picture));
        // By a window alone nothing in front of it matters.
        let mut source = open_shared(Shared::Window(board.window)).unwrap();
        let since = Instant::now();
        loop {
            assert!(since.elapsed() < Duration::from_secs(5), "it is not shown");
            let change = source.next(Duration::from_millis(100)).unwrap();
            let Some(p) = change.picture else { continue };
            assert_eq!((p.width % 2, p.height % 2), (0, 0));
            let seen = p.pixels.to_memory().unwrap();
            let middle = (p.height / 2 * p.width + p.width / 2) as usize * 4;
            if seen.data[middle..][..3] == [10, 200, 90] {
                break;
            }
        }
        assert!(closed.try_recv().is_err());
        board.post(WM_CLOSE);
        closed.recv_timeout(Duration::from_secs(5)).unwrap();
        // What was shared is gone, which is no change of its size.
        let since = Instant::now();
        while source.next(Duration::from_millis(100)).is_ok() {
            assert!(since.elapsed() < Duration::from_secs(5), "nobody says so");
        }
        let again = open_shared(Shared::Window(board.window)).err();
        assert_eq!(again, Some(Error::Failed("the window was closed".into())));
        // Closed from here, nobody is told.
        let (say, closed) = mpsc::channel::<()>();
        drop(Board::at(corner, "", move || say.send(()).unwrap()).unwrap());
        assert!(closed.try_recv().is_err());
    }

    #[test]
    fn a_picture_fills_the_window_one_way_and_is_in_the_middle_the_other() {
        let at = |r: RECT| (r.left, r.top, r.right, r.bottom);
        assert_eq!(at(fitted((200, 100), (100, 100))), (0, 25, 100, 75));
        assert_eq!(at(fitted((100, 200), (100, 100))), (25, 0, 75, 100));
        assert_eq!(at(fitted((16, 9), (1600, 900))), (0, 0, 1600, 900));
        assert_eq!(at(fitted((0, 0), (0, 0))), (0, 0, 0, 0));
    }
}
