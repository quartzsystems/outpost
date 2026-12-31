// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Core Graphics' own stream of a display. It is what there is at the login
//! window of a macOS older than 14.4; later ones have done away with it.

#![allow(deprecated)]

use std::sync::Arc;

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::{
    CGDisplayStream, CGDisplayStreamFrameStatus, CGDisplayStreamUpdate, CGError,
};
use objc2_core_video::kCVPixelFormatType_32BGRA;
use objc2_io_surface::{IOSurfaceLockOptions, IOSurfaceRef};

use super::{
    places::Place,
    stream::{Frames, copied, picture},
};
use crate::Error;

pub struct Stream {
    stream: CFRetained<CGDisplayStream>,
    frames: Arc<Frames>,
}

impl Stream {
    pub fn start(place: &Place) -> Result<Self, Error> {
        let frames = Arc::new(Frames::default());
        let queue = DispatchQueue::new("systems.quartz.outpost.screen", None);
        let put = frames.clone();
        let take = RcBlock::new(
            move |status: CGDisplayStreamFrameStatus,
                  _: u64,
                  surface: *mut IOSurfaceRef,
                  _: *const CGDisplayStreamUpdate| {
                if status == CGDisplayStreamFrameStatus::Stopped {
                    return put.end("the display's stream ended".into());
                }
                // SAFETY: null, or live while this runs.
                let Some(surface) = (unsafe { surface.as_ref() }) else {
                    return;
                };
                let seed = std::ptr::null_mut();
                // SAFETY: a live surface in the format that was asked for, which
                // has its rows for as long as it is locked.
                let bitmap = unsafe {
                    if surface.lock(IOSurfaceLockOptions::ReadOnly, seed) != 0 {
                        return;
                    }
                    let bitmap = copied(
                        surface.base_address().as_ptr().cast(),
                        surface.width(),
                        surface.height(),
                        surface.bytes_per_row(),
                    );
                    surface.unlock(IOSurfaceLockOptions::ReadOnly, seed);
                    bitmap
                };
                if let Some(bitmap) = bitmap {
                    put.put(picture(bitmap));
                }
            },
        );
        let (width, height) = (place.display.width, place.display.height);
        // SAFETY: a display of the system's, and a block that takes what it is
        // given on any thread, which the stream keeps.
        let stream = unsafe {
            CGDisplayStream::with_dispatch_queue(
                place.raw,
                width as usize,
                height as usize,
                kCVPixelFormatType_32BGRA.cast_signed(),
                None,
                &queue,
                RcBlock::as_ptr(&take),
            )
        };
        let stream = stream.ok_or_else(|| Error::Failed("the display is not captured".into()))?;
        let started = CGDisplayStream::start(Some(&stream));
        if started != CGError::Success {
            return Err(Error::Failed(format!(
                "the display is not captured: {started:?}"
            )));
        }
        Ok(Self { stream, frames })
    }

    pub fn frames(&self) -> &Frames {
        &self.frames
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        CGDisplayStream::stop(Some(&self.stream));
    }
}
