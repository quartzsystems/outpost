// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Screens on Windows.

#![allow(unsafe_code)]

mod cursor;
mod device;
mod duplication;
mod gdi;

use windows::{
    Win32::{
        Foundation::{LPARAM, RECT},
        Graphics::Gdi::{
            EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
        },
        UI::WindowsAndMessaging::MONITORINFOF_PRIMARY,
    },
    core::BOOL,
};

pub use device::{Device, Texture};

use crate::{Display, Error, Source};

fn failed(what: &str) -> impl FnOnce(windows::core::Error) -> Error {
    move |e| Error::Failed(format!("{what}: {}", e.message()))
}

/// Before anything else that has to do with the screen.
pub fn prepare() {
    service::desktop::see_pixels();
}

unsafe extern "system" fn each(monitor: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = u32::try_from(size_of::<MONITORINFOEXW>()).unwrap_or(0);
    // SAFETY: the structure is live and says how large it is; `list` is the
    // vector `displays` passes, which nothing else uses meanwhile.
    let list = unsafe {
        if !GetMonitorInfoW(monitor, (&raw mut info).cast::<MONITORINFO>()).as_bool() {
            return true.into();
        }
        &mut *(list.0 as *mut Vec<MONITORINFOEXW>)
    };
    list.push(info);
    true.into()
}

fn name(wide: &[u16]) -> String {
    let end = wide.iter().position(|c| *c == 0).unwrap_or(wide.len());
    String::from_utf16_lossy(&wide[..end])
}

/// The displays of the desktop that has the input now.
pub fn displays() -> Result<Vec<Display>, Error> {
    follow()?;
    let mut found: Vec<MONITORINFOEXW> = Vec::new();
    // SAFETY: `each` gets the vector as it is, and is not called any more
    // once this has returned.
    let ok =
        unsafe { EnumDisplayMonitors(None, None, Some(each), LPARAM(&raw mut found as isize)) };
    if !ok.as_bool() || found.is_empty() {
        return Err(Error::Failed("there is no display".into()));
    }
    let mut displays: Vec<Display> = found
        .iter()
        .map(|m| {
            let r = m.monitorInfo.rcMonitor;
            Display {
                id: 0,
                name: name(&m.szDevice),
                x: r.left,
                y: r.top,
                width: (r.right - r.left).unsigned_abs(),
                height: (r.bottom - r.top).unsigned_abs(),
                primary: m.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
            }
        })
        .collect();
    displays.sort_by(|a, b| (!a.primary, &a.name).cmp(&(!b.primary, &b.name)));
    for (id, display) in (1..).zip(&mut displays) {
        display.id = id;
    }
    Ok(displays)
}

/// Being on the desktop that has the input. While that changes there may be
/// none that lets us in.
fn follow() -> Result<(), Error> {
    service::desktop::follow()
        .map(|_| ())
        .map_err(|e| Error::Lost(format!("the desktop that has the input: {e}")))
}

/// Opens a display; 0 is the primary one.
pub fn open(display: u32) -> Result<Box<dyn Source>, Error> {
    let displays = displays()?;
    let display = displays
        .iter()
        .find(|d| d.id == display || display == 0 && d.primary)
        .ok_or_else(|| Error::Lost("there is no such display any more".into()))?;
    match duplication::Duplication::open(display) {
        Ok(source) => Ok(Box::new(source)),
        // Not now, but it can be.
        Err(Error::Lost(reason)) => Err(Error::Lost(reason)),
        Err(Error::Failed(reason)) => gdi::Gdi::open(display)
            .map(|source| Box::new(source) as Box<dyn Source>)
            .map_err(|e| Error::Failed(format!("{reason}; {e}"))),
    }
}

/// Plain GDI, whatever else there is.
pub fn open_plain(display: &Display) -> Result<Box<dyn Source>, Error> {
    follow()?;
    Ok(Box::new(gdi::Gdi::open(display)?))
}
