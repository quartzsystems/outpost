// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Screens on Windows.

#![allow(unsafe_code)]

mod cursor;
mod duplication;
mod gdi;

use windows::{
    Win32::{
        Foundation::{LPARAM, RECT},
        Graphics::{
            Direct3D11::{
                D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
                D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, ID3D11Device, ID3D11DeviceContext,
                ID3D11Texture2D,
            },
            Gdi::{
                EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
            },
        },
        UI::WindowsAndMessaging::MONITORINFOF_PRIMARY,
    },
    core::BOOL,
};

use crate::{Bitmap, Display, Error, Source};

/// A picture on the graphics adapter: blue, green, red and a byte that means
/// nothing. What is done with it is done with this device.
#[derive(Clone)]
pub struct Texture {
    pub texture: ID3D11Texture2D,
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
}

fn failed(what: &str) -> impl FnOnce(windows::core::Error) -> Error {
    move |e| Error::Failed(format!("{what}: {}", e.message()))
}

impl Texture {
    /// Copies the picture into memory.
    pub fn read(&self) -> Result<Bitmap, Error> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: writes the live structure it is given.
        unsafe { self.texture.GetDesc(&raw mut desc) };
        let (width, height) = (desc.Width, desc.Height);
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.MiscFlags = 0;
        #[allow(clippy::cast_sign_loss)]
        {
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        }
        let mut staging = None;
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: all interfaces are of this device, and every pointer is to
        // a live variable of the type the call reads or writes.
        let staging = unsafe {
            self.device
                .CreateTexture2D(&raw const desc, None, Some(&raw mut staging))
                .map_err(failed("a texture"))?;
            let staging = staging.ok_or(Error::Failed("no texture".into()))?;
            self.context.CopyResource(&staging, &self.texture);
            self.context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&raw mut mapped))
                .map_err(failed("reading a picture"))?;
            staging
        };
        let mut bitmap = Bitmap::new(width, height);
        let row = bitmap.row();
        for (y, line) in bitmap.data.chunks_exact_mut(row).enumerate() {
            // SAFETY: the texture is mapped, with `height` rows of at least
            // `row` bytes that are `RowPitch` apart.
            line.copy_from_slice(unsafe {
                std::slice::from_raw_parts(
                    mapped.pData.cast::<u8>().add(y * mapped.RowPitch as usize),
                    row,
                )
            });
        }
        // SAFETY: it is mapped, and nothing of it is used after this.
        unsafe { self.context.Unmap(&staging, 0) };
        Ok(bitmap)
    }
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
