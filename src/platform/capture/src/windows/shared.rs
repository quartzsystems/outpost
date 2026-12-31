// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A display or a single window of this computer, for somebody else to see:
//! Windows Graphics Capture draws the cursor into its pictures and leaves out
//! what asks to be left out.

use std::{sync::mpsc, time::Duration};

use windows::{
    Foundation::TypedEventHandler,
    Graphics::{
        Capture::{
            Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem,
            GraphicsCaptureSession,
        },
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
        SizeInt32,
    },
    Win32::{
        Foundation::{CloseHandle, HWND, LPARAM, POINT, TRUE},
        Graphics::{
            Direct3D11::{D3D11_BOX, ID3D11Texture2D},
            Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
            Dxgi::IDXGIDevice,
            Gdi::{MONITOR_DEFAULTTONULL, MonitorFromPoint},
        },
        System::{
            Threading::{
                OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW,
            },
            WinRT::{
                Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess},
                Graphics::Capture::IGraphicsCaptureItemInterop,
            },
        },
        UI::WindowsAndMessaging::{
            EnumWindows, GWL_EXSTYLE, GetWindowLongPtrW, GetWindowTextW, GetWindowThreadProcessId,
            IsIconic, IsWindow, IsWindowVisible, WS_EX_TOOLWINDOW,
        },
    },
    core::{BOOL, Interface, PWSTR, factory},
};

use super::{Device, Texture, displays, failed};
use crate::{Change, Error, Offer, Picture, Pixels, Shared, Source, now_us};

/// Whether this Windows can: since version 1903 of Windows 10, where a program
/// may say itself what is captured.
fn can_share() -> bool {
    GraphicsCaptureSession::IsSupported().unwrap_or(false)
        && factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().is_ok()
}

/// Why nothing of this computer can be shared, for people.
pub fn cannot_share() -> Option<&'static str> {
    (!can_share()).then_some("Needs Windows 10 version 1903 or later on this computer.")
}

unsafe extern "system" fn each(window: HWND, list: LPARAM) -> BOOL {
    // SAFETY: the vector `offers` passes, which nothing else uses meanwhile.
    unsafe { &mut *(list.0 as *mut Vec<HWND>) }.push(window);
    TRUE
}

/// The program a window is of.
fn program(window: HWND) -> Option<String> {
    let mut process = 0;
    let mut path = [0u16; 1024];
    let mut length = u32::try_from(path.len()).unwrap_or(0);
    // SAFETY: plain calls with pointers to live variables; the length says how
    // large the buffer is; the handle is closed once.
    unsafe {
        GetWindowThreadProcessId(window, Some(&raw mut process));
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).ok()?;
        let named = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &raw mut length,
        );
        let _ = CloseHandle(handle);
        named.ok()?;
    }
    Some(String::from_utf16_lossy(&path[..length as usize]))
}

/// A window's title, if people see the window and would know it by that.
fn title(window: HWND) -> Option<String> {
    let mut cloaked = 0u32;
    let mut text = [0u16; 256];
    // SAFETY: plain calls with a window that may be gone, which they say, and
    // pointers to live variables of the sizes that are said.
    let length = unsafe {
        let style = GetWindowLongPtrW(window, GWL_EXSTYLE);
        if !IsWindowVisible(window).as_bool()
            || IsIconic(window).as_bool()
            || style & WS_EX_TOOLWINDOW.0 as isize != 0
        {
            return None;
        }
        // Windows keeps some that are nowhere to be seen.
        let _ = DwmGetWindowAttribute(window, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4);
        GetWindowTextW(window, &mut text)
    };
    let title = String::from_utf16_lossy(&text[..usize::try_from(length).unwrap_or(0)]);
    (cloaked == 0 && !title.trim().is_empty()).then_some(title)
}

/// All that can be shared: the displays, then the windows from front to back,
/// without those of this very program.
pub fn offers() -> Result<Vec<Offer>, Error> {
    let displays = displays()?;
    let mut offers: Vec<Offer> = (1..)
        .zip(&displays)
        .map(|(number, d)| Offer {
            what: Shared::Display(d.id),
            name: format!("Monitor {number}: {} × {}", d.width, d.height),
        })
        .collect();
    let ours = std::env::current_exe().ok();
    let ours = ours.map(|p| p.to_string_lossy().to_lowercase());
    let mut windows: Vec<HWND> = Vec::new();
    // SAFETY: `each` gets the vector as it is, and is not called any more once
    // this has returned.
    unsafe { EnumWindows(Some(each), LPARAM(&raw mut windows as isize)) }
        .map_err(failed("the windows"))?;
    for window in windows {
        let Some(name) = title(window) else { continue };
        let of = program(window).map(|p| p.to_lowercase());
        // The desktop itself is a window as well.
        if of.is_some() && of == ours || name == "Program Manager" {
            continue;
        }
        offers.push(Offer {
            what: Shared::Window(window.0 as isize),
            name,
        });
    }
    Ok(offers)
}

/// Whether it is there, however it looks. Windows tells only programs with a
/// message loop when it is not any more.
fn is_there(what: Shared) -> bool {
    match what {
        Shared::Display(id) => {
            displays().is_ok_and(|all| all.iter().any(|d| d.id == id || id == 0 && d.primary))
        }
        // SAFETY: only asks about a handle, whatever it is.
        Shared::Window(window) => unsafe { IsWindow(Some(HWND(window as *mut _))) }.as_bool(),
        Shared::Asked => false,
    }
}

fn item(what: Shared) -> Result<GraphicsCaptureItem, Error> {
    let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
        .map_err(failed("Windows Graphics Capture"))?;
    match what {
        Shared::Display(id) => {
            let displays = displays()?;
            let display = displays.iter().find(|d| d.id == id || id == 0 && d.primary);
            let display =
                display.ok_or_else(|| Error::Failed("the monitor is not there any more".into()))?;
            let at = POINT {
                x: display.x,
                y: display.y,
            };
            // SAFETY: plain calls with values.
            unsafe { interop.CreateForMonitor(MonitorFromPoint(at, MONITOR_DEFAULTTONULL)) }
                .map_err(failed("the monitor"))
        }
        Shared::Window(window) => {
            let window = HWND(window as *mut _);
            if !is_there(what) {
                return Err(Error::Failed("the window was closed".into()));
            }
            // SAFETY: a plain call with a window that may be gone, which it
            // says.
            unsafe { interop.CreateForWindow(window) }.map_err(failed("the window"))
        }
        Shared::Asked => Err(Error::Failed("Windows asks nobody what to share".into())),
    }
}

/// The largest picture inside that encoders can work with: they want even
/// sides.
fn even(size: SizeInt32) -> (u32, u32) {
    let side = |v: i32| (u32::try_from(v).unwrap_or(0) & !1).max(2);
    (side(size.Width), side(size.Height))
}

struct Shares {
    device: Device,
    what: Shared,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    news: mpsc::Receiver<()>,
    /// Pictures are copied here in turn: the one before may still be needed.
    copies: [ID3D11Texture2D; 2],
    next: usize,
    /// Of what is shared, as it was when this began.
    size: SizeInt32,
}

impl Drop for Shares {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

/// Opens it. If it changes its size, [`Error::Lost`] says that it is to be
/// opened again.
pub fn open_shared(what: Shared) -> Result<Box<dyn Source>, Error> {
    let item = item(what)?;
    let size = item.Size().map_err(failed("its size"))?;
    let (width, height) = even(size);
    let device = Device::new(None)?;
    let dxgi: IDXGIDevice = device.device.cast().map_err(failed("Direct3D"))?;
    // SAFETY: a plain call on an interface that is alive.
    let direct: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }
        .and_then(|d| d.cast())
        .map_err(failed("Direct3D"))?;
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
        &direct,
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        2,
        size,
    )
    .map_err(failed("Windows Graphics Capture"))?;
    let (say, news) = mpsc::channel();
    pool.FrameArrived(&TypedEventHandler::new(move |_, _| {
        let _ = say.send(());
        Ok(())
    }))
    .map_err(failed("Windows Graphics Capture"))?;
    let session = pool
        .CreateCaptureSession(&item)
        .map_err(failed("Windows Graphics Capture"))?;
    // Windows 10 always draws a border around it.
    let _ = session.SetIsBorderRequired(false);
    session
        .StartCapture()
        .map_err(failed("Windows Graphics Capture"))?;
    Ok(Box::new(Shares {
        copies: [device.empty(width, height)?, device.empty(width, height)?],
        device,
        what,
        pool,
        session,
        news,
        next: 0,
        size,
    }))
}

impl Shares {
    fn take(&mut self, frame: &Direct3D11CaptureFrame) -> Result<Picture, Error> {
        let captured_us = now_us();
        let texture: ID3D11Texture2D = frame
            .Surface()
            .and_then(|s| s.cast::<IDirect3DDxgiInterfaceAccess>())
            // SAFETY: a plain call on an interface that is alive.
            .and_then(|a| unsafe { a.GetInterface() })
            .map_err(failed("a picture"))?;
        let (width, height) = even(self.size);
        let copy = &self.copies[self.next];
        let all = D3D11_BOX {
            left: 0,
            top: 0,
            front: 0,
            right: width,
            bottom: height,
            back: 1,
        };
        // SAFETY: both are textures of this device and format; what is copied
        // is as large as the copy, and not larger than the pool's pictures. A
        // window of one pixel is copied as far as there is something.
        unsafe {
            self.device.context.CopySubresourceRegion(
                copy,
                0,
                0,
                0,
                0,
                &texture,
                0,
                Some(&raw const all),
            );
        }
        self.next = 1 - self.next;
        Ok(Picture {
            width,
            height,
            changed_us: captured_us,
            captured_us,
            pixels: Pixels::Texture(Texture {
                texture: copy.clone(),
                device: self.device.clone(),
                held: std::sync::Arc::default(),
            }),
        })
    }
}

impl Source for Shares {
    fn name(&self) -> &'static str {
        "Windows Graphics Capture"
    }

    fn size(&self) -> (u32, u32) {
        even(self.size)
    }

    fn device(&self) -> Option<Device> {
        Some(self.device.clone())
    }

    fn next(&mut self, wait: Duration) -> Result<Change, Error> {
        if self.news.recv_timeout(wait).is_err() {
            // Opening it again says what became of it.
            return if is_there(self.what) {
                Ok(Change::default())
            } else {
                Err(Error::Lost("it is not there any more".into()))
            };
        }
        while self.news.try_recv().is_ok() {}
        // Only the newest counts.
        let mut newest = None;
        while let Ok(frame) = self.pool.TryGetNextFrame() {
            newest = Some(frame);
        }
        let Some(frame) = newest else {
            return Ok(Change::default());
        };
        let size = frame.ContentSize().map_err(failed("a picture"))?;
        if size != self.size {
            return Err(Error::Lost("it changed its size".into()));
        }
        let picture = self.take(&frame);
        let _ = frame.Close();
        Ok(Change {
            picture: Some(picture?),
            ..Change::default()
        })
    }
}
