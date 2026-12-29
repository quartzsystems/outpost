// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Desktop Duplication: the graphics adapter hands over each new picture of a
//! display, and what its cursor does.

use std::{sync::Arc, time::Duration};

use windows::{
    Win32::{
        Graphics::{
            Direct3D11::ID3D11Texture2D,
            Dxgi::{
                Common::{DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED},
                CreateDXGIFactory1, DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_NOT_CURRENTLY_AVAILABLE,
                DXGI_ERROR_SESSION_DISCONNECTED, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
                DXGI_OUTDUPL_POINTER_SHAPE_INFO, DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR,
                DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR,
                DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME, IDXGIAdapter1, IDXGIFactory1,
                IDXGIOutput1, IDXGIOutputDuplication,
            },
        },
        System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
    },
    core::Interface,
};

use super::{Device, Texture, cursor, failed};
use crate::{Change, Cursor, Display, Error, Picture, Pixels, Shape, Source, now_us};

pub struct Duplication {
    device: Device,
    duplication: IDXGIOutputDuplication,
    /// Pictures are copied here in turn: the one before may still be needed.
    copies: [ID3D11Texture2D; 2],
    next: usize,
    width: u32,
    height: u32,
    first: bool,
    hot: (i32, i32),
}

/// The adapter that has the display, and its output there.
fn find(name: &str) -> Result<Option<(IDXGIAdapter1, IDXGIOutput1)>, Error> {
    // SAFETY: plain calls on interfaces that are alive; an error at the end
    // of each list is what ends the loops.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().map_err(failed("DXGI"))?;
        let mut adapters = 0;
        while let Ok(adapter) = factory.EnumAdapters1(adapters) {
            adapters += 1;
            let mut outputs = 0;
            while let Ok(output) = adapter.EnumOutputs(outputs) {
                outputs += 1;
                let desc = output.GetDesc().map_err(failed("an output"))?;
                if super::name(&desc.DeviceName) == name {
                    return Ok(Some((adapter, output.cast().map_err(failed("an output"))?)));
                }
            }
        }
    }
    Ok(None)
}

impl Duplication {
    /// An error that is no loss means that this display cannot be captured
    /// this way.
    pub fn open(display: &Display) -> Result<Self, Error> {
        let (adapter, output) = find(&display.name)?
            .ok_or_else(|| Error::Failed("no graphics adapter has the display".into()))?;
        let device = Device::on(&adapter)?;
        // SAFETY: plain calls on interfaces that are alive.
        let (duplication, desc) = unsafe {
            let duplication = output.DuplicateOutput(&device.device).map_err(|e| {
                let reason = format!("Desktop Duplication: {}", e.message());
                match e.code() {
                    // The desktop is being switched, or too many capture.
                    windows::Win32::Foundation::E_ACCESSDENIED
                    | DXGI_ERROR_ACCESS_LOST
                    | DXGI_ERROR_SESSION_DISCONNECTED
                    | DXGI_ERROR_NOT_CURRENTLY_AVAILABLE => Error::Lost(reason),
                    _ => Error::Failed(reason),
                }
            })?;
            let desc = duplication.GetDesc();
            (duplication, desc)
        };
        // Pictures of a display that is turned come as they were before.
        if desc.Rotation != DXGI_MODE_ROTATION_IDENTITY
            && desc.Rotation != DXGI_MODE_ROTATION_UNSPECIFIED
        {
            return Err(Error::Failed("the display is turned".into()));
        }
        let (width, height) = (desc.ModeDesc.Width, desc.ModeDesc.Height);
        Ok(Self {
            copies: [device.empty(width, height)?, device.empty(width, height)?],
            device,
            duplication,
            next: 0,
            width,
            height,
            first: true,
            hot: (0, 0),
        })
    }

    fn shape(&self, size: u32) -> Option<Shape> {
        let mut bytes = vec![0u8; size as usize];
        let mut info = DXGI_OUTDUPL_POINTER_SHAPE_INFO::default();
        let mut needed = 0;
        // SAFETY: the buffer is as large as is said, and the others are live
        // variables of the types the call writes.
        unsafe {
            self.duplication.GetFramePointerShape(
                size,
                bytes.as_mut_ptr().cast(),
                &raw mut needed,
                &raw mut info,
            )
        }
        .ok()?;
        let kind = info.Type.cast_signed();
        let pitch = info.Pitch as usize;
        let mut height = info.Height;
        let pixels = if kind == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 {
            height /= 2;
            cursor::monochrome(info.Width, height, pitch, &bytes)
        } else if kind == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR.0 {
            cursor::colored(info.Width, height, pitch, &bytes, false)
        } else if kind == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR.0 {
            cursor::colored(info.Width, height, pitch, &bytes, true)
        } else {
            return None;
        };
        let hot = |v: i32| u32::try_from(v).unwrap_or(0);
        let hot = (hot(info.HotSpot.x), hot(info.HotSpot.y));
        Some(cursor::shape(info.Width, height, hot, &pixels))
    }
}

/// A time of the performance counter, in microseconds since 1970.
fn since_1970(counter: i64) -> i64 {
    let (mut now, mut frequency) = (0, 0);
    // SAFETY: both write a live number. They do not fail on any Windows we
    // run on; if they did, zeros would remain.
    unsafe {
        let _ = QueryPerformanceCounter(&raw mut now);
        let _ = QueryPerformanceFrequency(&raw mut frequency);
    }
    let ago = i128::from(now - counter) * 1_000_000 / i128::from(frequency.max(1));
    now_us() - i64::try_from(ago.clamp(0, 1_000_000)).unwrap_or(0)
}

impl Source for Duplication {
    fn name(&self) -> &'static str {
        "Desktop Duplication"
    }

    fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn device(&self) -> Option<Device> {
        Some(self.device.clone())
    }

    fn next(&mut self, wait: Duration) -> Result<Change, Error> {
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        let wait = u32::try_from(wait.as_millis()).unwrap_or(u32::MAX);
        // SAFETY: both pointers are to live variables of the types the call
        // writes.
        let got = unsafe {
            self.duplication
                .AcquireNextFrame(wait, &raw mut info, &raw mut resource)
        };
        if let Err(e) = got {
            return if e.code() == DXGI_ERROR_WAIT_TIMEOUT {
                Ok(Change::default())
            } else {
                Err(Error::Lost(e.message()))
            };
        }
        let mut change = Change::default();
        if info.PointerShapeBufferSize > 0
            && let Some(shape) = self.shape(info.PointerShapeBufferSize)
        {
            self.hot = (shape.hot_x.cast_signed(), shape.hot_y.cast_signed());
            change.shape = Some(shape);
        }
        if info.LastMouseUpdateTime != 0 {
            let at = info.PointerPosition;
            change.cursor = Some(Cursor {
                x: at.Position.x + self.hot.0,
                y: at.Position.y + self.hot.1,
                visible: at.Visible.as_bool(),
            });
        }
        if (info.LastPresentTime != 0 || self.first)
            && let Some(texture) = resource.and_then(|r| r.cast::<ID3D11Texture2D>().ok())
        {
            let copy = &self.copies[self.next];
            // SAFETY: both are textures of this device, of the same size and
            // format.
            unsafe { self.device.context.CopyResource(copy, &texture) };
            self.next = 1 - self.next;
            let captured_us = now_us();
            change.picture = Some(Picture {
                width: self.width,
                height: self.height,
                changed_us: if self.first {
                    captured_us
                } else {
                    since_1970(info.LastPresentTime)
                },
                captured_us,
                pixels: Pixels::Texture(Texture {
                    texture: copy.clone(),
                    device: self.device.clone(),
                    // The next but one overwrites it: the newest is what
                    // counts here.
                    held: Arc::default(),
                }),
            });
            self.first = false;
        }
        // SAFETY: a frame was acquired, and nothing of it is used any more.
        unsafe { self.duplication.ReleaseFrame() }.map_err(|e| Error::Lost(e.message()))?;
        Ok(change)
    }
}
