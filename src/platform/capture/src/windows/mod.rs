// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Screens on Windows.

#![allow(unsafe_code)]

mod board;
mod cover;
mod cursor;
mod device;
mod duplication;
mod gdi;
mod shared;

use windows::{
    Win32::{
        Foundation::{LPARAM, RECT},
        Graphics::Gdi::{
            DISPLAY_DEVICEW, EnumDisplayDevicesW, EnumDisplayMonitors, GetMonitorInfoW, HDC,
            HMONITOR, MONITORINFO, MONITORINFOEXW,
        },
        UI::WindowsAndMessaging::{EDD_GET_DEVICE_INTERFACE_NAME, MONITORINFOF_PRIMARY},
    },
    core::{BOOL, PCWSTR},
};

pub use board::Board;
pub use cover::{Cover, can_cover};
pub use device::{Device, Texture};
pub use shared::{cannot_share, offers, open_shared};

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

/// What Windows knows the monitor on this output by: the same for as long as
/// it is plugged in where it is. Empty if there is none.
fn monitor(output: &[u16]) -> String {
    let mut device = DISPLAY_DEVICEW {
        cb: u32::try_from(size_of::<DISPLAY_DEVICEW>()).unwrap_or(0),
        ..DISPLAY_DEVICEW::default()
    };
    // SAFETY: the name is Windows' own and ends with a zero, and the structure
    // is live and says how large it is.
    let found = unsafe {
        EnumDisplayDevicesW(
            PCWSTR(output.as_ptr()),
            0,
            &raw mut device,
            EDD_GET_DEVICE_INTERFACE_NAME,
        )
    };
    if found.as_bool() {
        name(&device.DeviceID)
    } else {
        String::new()
    }
}

/// A number for a display that no other has and that it always gets again.
/// FNV-1a.
fn number(of: &str) -> u32 {
    of.bytes().fold(0x811c_9dc5, |hash, b| {
        (hash ^ u32::from(b)).wrapping_mul(0x0100_0193)
    })
}

/// The displays of the desktop that has the input now, by their outputs.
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
                id: number(&monitor(&m.szDevice)),
                name: name(&m.szDevice),
                x: r.left,
                y: r.top,
                width: (r.right - r.left).unsigned_abs(),
                height: (r.bottom - r.top).unsigned_abs(),
                primary: m.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
            }
        })
        .collect();
    // DISPLAY10 comes after DISPLAY9.
    displays.sort_by(|a, b| (a.name.len(), &a.name).cmp(&(b.name.len(), &b.name)));
    // Those Windows does not tell apart go by their output, and no number is
    // the one that stands for the primary display.
    for i in 0..displays.len() {
        while displays[i].id == 0 || displays[..i].iter().any(|d| d.id == displays[i].id) {
            displays[i].id = number(&format!("{} {}", displays[i].name, displays[i].id));
        }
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
