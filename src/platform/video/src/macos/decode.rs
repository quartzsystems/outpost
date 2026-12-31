// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

use std::{
    ptr::{NonNull, null, null_mut},
    sync::{Arc, Mutex, PoisonError},
};

use block2::RcBlock;
use capture::{Bitmap, Pixels};
use objc2_core_foundation::{CFBoolean, CFNumber, CFRetained, CFType};
use objc2_core_media::{
    CMBlockBuffer, CMFormatDescription, CMSampleBuffer, CMTime, CMVideoFormatDescription,
    CMVideoFormatDescriptionCreateFromH264ParameterSets, kCMBlockBufferAssureMemoryNowFlag,
};
use objc2_core_video::{
    CVImageBuffer, CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane,
    CVPixelBufferGetHeight, CVPixelBufferGetPlaneCount, CVPixelBufferGetWidth,
    CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
    kCVPixelBufferPixelFormatTypeKey, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};
use objc2_video_toolbox::{
    VTDecodeFrameFlags, VTDecodeInfoFlags, VTDecompressionSession, VTSessionCopyProperty,
    kVTDecompressionPropertyKey_UsingHardwareAcceleratedVideoDecoder,
};

use super::{check, dictionary};
use crate::{Decoder, Error, color, units};

pub fn decoder(width: u32, height: u32) -> Result<Box<dyn Decoder>, Error> {
    Ok(Box::new(System {
        size: (width, height),
        parameters: Vec::new(),
        session: None,
        // Until there is one to ask: every Mac that is left has it.
        hardware: true,
    }))
}

struct Session {
    session: CFRetained<VTDecompressionSession>,
    format: CFRetained<CMVideoFormatDescription>,
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: nothing is decoded any more.
        unsafe { self.session.invalidate() };
    }
}

impl Session {
    fn new(parameters: &[Vec<u8>]) -> Result<Self, Error> {
        let none = || Error("a stream without parameters".into());
        let units: Option<Vec<NonNull<u8>>> = parameters
            .iter()
            .map(|p| NonNull::new(p.as_ptr().cast_mut()))
            .collect();
        let (units, sizes) = (units.ok_or_else(none)?, parameters.iter().map(Vec::len));
        let sizes: Vec<usize> = sizes.collect();
        if units.is_empty() {
            return Err(none());
        }
        let (mut format, mut session) = (null(), null_mut());
        let nv12 = CFNumber::new_i32(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange.cast_signed());
        // SAFETY: as many units as are said with the size of each, which are only
        // read; places for what is made, which is ours to give back; the system's
        // own name with a value as it wants it.
        unsafe {
            let status = CMVideoFormatDescriptionCreateFromH264ParameterSets(
                None,
                units.len(),
                NonNull::from(&units[0]),
                NonNull::from(&sizes[0]),
                4,
                NonNull::from(&mut format),
            );
            check(status, "the stream's parameters")?;
            let format: CFRetained<CMFormatDescription> =
                CFRetained::from_raw(NonNull::new(format.cast_mut()).ok_or_else(none)?);
            let to = dictionary(&[(kCVPixelBufferPixelFormatTypeKey, &*nv12)]);
            let status = VTDecompressionSession::create(
                None,
                &format,
                None,
                Some(to.as_opaque()),
                null(),
                NonNull::from(&mut session),
            );
            check(status, "a decoder")?;
            let session = CFRetained::from_raw(NonNull::new(session).ok_or_else(none)?);
            Ok(Self { session, format })
        }
    }

    fn hardware(&self) -> bool {
        let mut value: *mut CFType = null_mut();
        // SAFETY: a live session, the system's own name, and a place for the value,
        // which is ours to give back.
        let value = unsafe {
            VTSessionCopyProperty(
                self.session.as_ref(),
                kVTDecompressionPropertyKey_UsingHardwareAcceleratedVideoDecoder,
                None,
                (&raw mut value).cast(),
            );
            NonNull::new(value).map(|v| CFRetained::from_raw(v))
        };
        let value = value.and_then(|v| v.downcast::<CFBoolean>().ok());
        value.is_some_and(|v| v.as_bool())
    }

    fn sample(&self, data: &[u8]) -> Result<CFRetained<CMSampleBuffer>, Error> {
        let none = || Error("no room for a picture".into());
        let (mut block, mut sample) = (null_mut(), null_mut());
        let from = NonNull::new(data.as_ptr().cast_mut()).ok_or_else(none)?;
        let size = data.len();
        // SAFETY: the block has its own memory, as much as is copied into it; places
        // for what is made, which is ours to give back.
        unsafe {
            let status = CMBlockBuffer::create_with_memory_block(
                None,
                null_mut(),
                size,
                None,
                null(),
                0,
                size,
                kCMBlockBufferAssureMemoryNowFlag,
                NonNull::from(&mut block),
            );
            check(status, "a picture")?;
            let block: CFRetained<CMBlockBuffer> =
                CFRetained::from_raw(NonNull::new(block).ok_or_else(none)?);
            let status = CMBlockBuffer::replace_data_bytes(from.cast(), &block, 0, size);
            check(status, "a picture")?;
            let status = CMSampleBuffer::create_ready(
                None,
                Some(&block),
                Some(&self.format),
                1,
                0,
                null(),
                1,
                &raw const size,
                NonNull::from(&mut sample),
            );
            check(status, "a picture")?;
            Ok(CFRetained::from_raw(NonNull::new(sample).ok_or_else(none)?))
        }
    }

    fn decode(&self, data: &[u8], size: (u32, u32)) -> Result<Option<Bitmap>, Error> {
        let sample = self.sample(data)?;
        type Made = Option<Result<Option<Bitmap>, Error>>;
        let made: Arc<Mutex<Made>> = Arc::default();
        let put = made.clone();
        let done = RcBlock::new(
            move |status: i32,
                  _: VTDecodeInfoFlags,
                  image: *mut CVImageBuffer,
                  _: CMTime,
                  _: CMTime| {
                let bitmap = match check(status, "a picture") {
                    Err(e) => Err(e),
                    // SAFETY: null, or live while this runs.
                    Ok(()) => unsafe { image.as_ref() }.map(|i| read(i, size)).transpose(),
                };
                *put.lock().unwrap_or_else(PoisonError::into_inner) = Some(bitmap);
            },
        );
        // SAFETY: a live session and sample, and a block that is there until the
        // picture is complete, which without a flag it is when this returns.
        unsafe {
            let status = self.session.decode_frame_with_output_handler(
                &sample,
                VTDecodeFrameFlags(0),
                null_mut(),
                RcBlock::as_ptr(&done),
            );
            check(status, "a picture")?;
            check(self.session.wait_for_asynchronous_frames(), "a picture")?;
        }
        let made = made.lock().unwrap_or_else(PoisonError::into_inner).take();
        made.unwrap_or(Ok(None))
    }
}

/// The part of a decoded picture that is shown.
fn read(from: &CVImageBuffer, (width, height): (u32, u32)) -> Result<Bitmap, Error> {
    let only_read = CVPixelBufferLockFlags::ReadOnly;
    let (w, h) = (CVPixelBufferGetWidth(from), CVPixelBufferGetHeight(from));
    if w < width as usize || h < height as usize || CVPixelBufferGetPlaneCount(from) != 2 {
        return Err(Error("a picture of another size".into()));
    }
    // SAFETY: a live buffer with two planes, one with a row of bytes for each of
    // the picture's and one for each two, which stay where they are for as long as
    // it is locked. The last row may end with its pixels.
    unsafe {
        check(CVPixelBufferLockBaseAddress(from, only_read), "a picture")?;
        let plane = |i: usize, rows: usize| {
            let base = CVPixelBufferGetBaseAddressOfPlane(from, i).cast::<u8>();
            let row = CVPixelBufferGetBytesPerRowOfPlane(from, i);
            let size = row * (rows - 1) + w.next_multiple_of(2).min(row);
            let is_there = !base.is_null() && rows > 0 && row >= w;
            is_there.then(|| (std::slice::from_raw_parts(base, size), row))
        };
        let bitmap = plane(0, h).zip(plane(1, h.div_ceil(2))).map(
            |((light, light_row), (colors, colors_row))| {
                color::from_nv12([light, colors], [light_row, colors_row], width, height)
            },
        );
        CVPixelBufferUnlockBaseAddress(from, only_read);
        bitmap.ok_or(Error("a picture without pixels".into()))
    }
}

struct System {
    /// Of what is shown, which may be less than the video has.
    size: (u32, u32),
    /// As the stream said them last.
    parameters: Vec<Vec<u8>>,
    session: Option<Session>,
    hardware: bool,
}

impl Decoder for System {
    fn name(&self) -> String {
        "VideoToolbox".into()
    }

    fn hardware(&self) -> bool {
        self.hardware
    }

    fn decode(&mut self, data: &[u8]) -> Result<Option<Pixels>, Error> {
        let (mut parameters, mut picture) = (Vec::new(), Vec::new());
        for unit in units::split(data) {
            match units::kind(unit) {
                units::SEQUENCE | units::PICTURE => {
                    parameters.push(units::once(unit).to_vec());
                }
                units::DELIMITER => {}
                _ => {
                    let size = u32::try_from(unit.len());
                    let size = size.map_err(|_| Error("too large a picture".into()))?;
                    picture.extend(size.to_be_bytes());
                    picture.extend(unit);
                }
            }
        }
        let begins = parameters.iter().any(|p| units::kind(p) == units::SEQUENCE);
        let parameters = units::applying(&self.parameters, parameters);
        // Without a session only a picture that stands alone can begin one.
        let changed = self.session.is_some() && parameters != self.parameters;
        if changed || begins && self.session.is_none() {
            self.session = None;
            let session = Session::new(&parameters)?;
            self.hardware = session.hardware();
            self.session = Some(session);
            self.parameters = parameters;
        }
        if picture.is_empty() {
            return Ok(None);
        }
        let session = self.session.as_ref();
        let session = session.ok_or(Error("the stream has not begun".into()))?;
        let bitmap = session.decode(&picture, self.size);
        if bitmap.is_err() {
            // The next picture that stands alone begins anew.
            self.session = None;
        }
        Ok(bitmap?.map(|b| Pixels::Memory(Arc::new(b))))
    }
}
