// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Covering a device's displays with black that only people in front of them
//! see: Windows leaves such windows out of everything that captures.

use std::{
    sync::{Once, mpsc},
    thread,
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::{BLACK_BRUSH, GetStockObject, HBRUSH},
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWL_EXSTYLE,
            GetWindowDisplayAffinity, GetWindowLongPtrW, GetWindowRect, HWND_TOPMOST,
            IsWindowVisible, LWA_ALPHA, MSG, PM_REMOVE, PeekMessageW, RegisterClassW,
            SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetLayeredWindowAttributes,
            SetWindowDisplayAffinity, SetWindowPos, ShowWindow, WDA_EXCLUDEFROMCAPTURE, WNDCLASSW,
            WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
            WS_POPUP,
        },
    },
    core::w,
};

use super::failed;
use crate::{Display, Error};

/// How often the covers are brought to the top and looked after.
const EVERY: Duration = Duration::from_millis(50);
/// While the desktop changes there may be none to cover for so long.
const PATIENCE: Duration = Duration::from_secs(2);

/// Black over every display, also over those that are plugged in later, for as
/// long as this is there. Mouse and keyboard go through it.
pub struct Cover {
    end: Option<mpsc::Sender<()>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Cover {
    /// Covers them all, or none. `lost` is told once, with the reason, if they
    /// are not covered any more.
    pub fn new(lost: impl FnOnce(String) + Send + 'static) -> Result<Self, Error> {
        Self::over(super::displays, lost)
    }

    /// Covers what `areas` says, whenever that changes.
    pub(super) fn over(
        areas: impl Fn() -> Result<Vec<Display>, Error> + Send + 'static,
        lost: impl FnOnce(String) + Send + 'static,
    ) -> Result<Self, Error> {
        let (end, ended) = mpsc::channel::<()>();
        let (say, said) = mpsc::channel();
        let thread = thread::spawn(move || {
            let mut windows = Windows::default();
            let first = areas().and_then(|areas| windows.arrange(areas));
            let begun = first.is_ok();
            let _ = say.send(first);
            if !begun {
                return;
            }
            if let Err(e) = windows.keep(&areas, &ended) {
                // First of all nobody is to rely on it any more.
                lost(e.to_string());
            }
        });
        match said.recv() {
            Ok(Ok(())) => Ok(Self {
                end: Some(end),
                thread: Some(thread),
            }),
            Ok(Err(e)) => Err(e),
            Err(_) => Err(Error::Failed("the cover has ended".into())),
        }
    }
}

impl Drop for Cover {
    fn drop(&mut self) {
        drop(self.end.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Whether this Windows can leave a window out of captures: since version 2004
/// of Windows 10. A window of no size is asked, which nobody sees.
pub fn can_cover() -> bool {
    let nowhere = Display {
        id: 0,
        name: String::new(),
        x: 0,
        y: 0,
        width: 0,
        height: 0,
        primary: false,
    };
    // On a thread of its own: one with windows stays on its desktop.
    let asked = thread::spawn(move || Window::over(nowhere).is_ok());
    asked.join().unwrap_or(false)
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wide: WPARAM,
    long: LPARAM,
) -> LRESULT {
    // SAFETY: just what Windows passed.
    unsafe { DefWindowProcW(window, message, wide, long) }
}

/// One display's cover.
struct Window {
    handle: HWND,
    display: Display,
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: this thread made it, and it is destroyed once.
        let _ = unsafe { DestroyWindow(self.handle) };
    }
}

impl Window {
    fn over(display: Display) -> Result<Self, Error> {
        static CLASS: Once = Once::new();
        let class = w!("OutpostCover");
        // SAFETY: the class and all texts are static; the procedure is the
        // system's own; the brush is one of the system's and never deleted.
        let handle = unsafe {
            CLASS.call_once(|| {
                RegisterClassW(&WNDCLASSW {
                    lpfnWndProc: Some(procedure),
                    hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
                    lpszClassName: class,
                    ..WNDCLASSW::default()
                });
            });
            CreateWindowExW(
                WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT,
                class,
                class,
                WS_POPUP,
                display.x,
                display.y,
                display.width.cast_signed(),
                display.height.cast_signed(),
                None,
                None,
                None,
                None,
            )
        }
        .map_err(failed("a cover"))?;
        let window = Self { handle, display };
        // SAFETY: plain calls on the window that was just made. It is shown
        // only once it is left out of captures.
        unsafe {
            SetWindowDisplayAffinity(handle, WDA_EXCLUDEFROMCAPTURE)
                .map_err(failed("leaving a cover out of captures"))?;
            SetLayeredWindowAttributes(handle, COLORREF(0), 255, LWA_ALPHA)
                .map_err(failed("a cover"))?;
            let _ = ShowWindow(handle, SW_SHOWNOACTIVATE);
        }
        Ok(window)
    }

    /// Whether it is still where it was put, black, on top and left out.
    fn holds(&self) -> bool {
        let (mut affinity, mut at) = (0, RECT::default());
        // SAFETY: plain calls on a window that is alive, with pointers to
        // live variables.
        unsafe {
            let raised = SetWindowPos(
                self.handle,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
            );
            let style = GetWindowLongPtrW(self.handle, GWL_EXSTYLE);
            raised.is_ok()
                && IsWindowVisible(self.handle).as_bool()
                && GetWindowDisplayAffinity(self.handle, &raw mut affinity).is_ok()
                && affinity == WDA_EXCLUDEFROMCAPTURE.0
                && style & WS_EX_TOPMOST.0 as isize != 0
                && GetWindowRect(self.handle, &raw mut at).is_ok()
                && (at.left, at.top) == (self.display.x, self.display.y)
                && at.right - at.left == self.display.width.cast_signed()
                && at.bottom - at.top == self.display.height.cast_signed()
        }
    }
}

/// The covers there are, all on one thread and one desktop.
#[derive(Default)]
struct Windows(Vec<Window>);

impl Windows {
    /// Covers these. Those that are covered already stay so.
    fn arrange(&mut self, areas: Vec<Display>) -> Result<(), Error> {
        let has = |windows: &[Window], area: &Display| windows.iter().any(|w| w.display == *area);
        for area in &areas {
            if !has(&self.0, area) {
                self.0.push(Window::over(area.clone())?);
            }
        }
        self.0.retain(|w| areas.contains(&w.display));
        Ok(())
    }

    fn look(&mut self, areas: &impl Fn() -> Result<Vec<Display>, Error>) -> Result<(), Error> {
        let moved = service::desktop::has_moved().map_err(|e| Error::Lost(e.to_string()))?;
        if moved {
            // Only a thread without windows can follow.
            self.0.clear();
        }
        self.arrange(areas()?)?;
        if self.0.iter().all(Window::holds) {
            Ok(())
        } else {
            self.0.clear();
            Err(Error::Failed("something took the cover away".into()))
        }
    }

    /// Looks after them until that is over, or not possible any more.
    fn keep(
        &mut self,
        areas: &impl Fn() -> Result<Vec<Display>, Error>,
        ended: &mpsc::Receiver<()>,
    ) -> Result<(), Error> {
        let mut good = Instant::now();
        while ended.recv_timeout(EVERY) == Err(mpsc::RecvTimeoutError::Timeout) {
            let mut message = MSG::default();
            // SAFETY: the structure is live; the messages are this thread's.
            unsafe {
                while PeekMessageW(&raw mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&raw const message);
                }
            }
            match self.look(areas) {
                Ok(()) => good = Instant::now(),
                Err(e) if good.elapsed() > PATIENCE => return Err(e),
                Err(_) => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::{Bitmap, windows::displays};

    /// Whether the corner of the screen is black for whoever captures it.
    fn is_black(primary: &Display) -> bool {
        let picture = captured(primary);
        let rows = picture.data.chunks(picture.row()).take(40);
        rows.flat_map(|row| row[..40 * 4].as_chunks::<4>().0)
            .all(|p| p[..3] == [0, 0, 0])
    }

    fn captured(primary: &Display) -> Bitmap {
        let mut source = crate::open_plain(primary).unwrap();
        loop {
            if let Some(picture) = source.next(Duration::from_millis(200)).unwrap().picture {
                return (*picture.pixels.to_memory().unwrap()).clone();
            }
        }
    }

    /// A small corner is covered for a moment, not somebody's whole screen.
    #[test]
    fn a_cover_is_there_and_nobody_who_captures_sees_it() {
        super::super::prepare();
        assert!(can_cover());
        let primary = displays().unwrap().into_iter().find(|d| d.primary).unwrap();
        let area = |width| Display {
            width,
            height: 40,
            ..primary.clone()
        };
        let was_black = is_black(&primary);
        let areas = Arc::new(Mutex::new(vec![area(40)]));
        let (say, said) = mpsc::channel();
        let cover = {
            let areas = areas.clone();
            let lost = move |reason| say.send(reason).unwrap();
            Cover::over(move || Ok(areas.lock().unwrap().clone()), lost).unwrap()
        };
        // The corner may be black by itself, which then says nothing.
        assert!(was_black || !is_black(&primary), "the cover is captured");
        *areas.lock().unwrap() = vec![area(60), area(20)];
        thread::sleep(EVERY * 4);
        assert!(said.try_recv().is_err(), "it follows");
        drop(cover);
        assert!(said.try_recv().is_err());
    }
}
