// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

use std::{
    ptr::{NonNull, null, null_mut},
    sync::{Arc, Mutex, PoisonError},
};

use block2::RcBlock;
use capture::{Device, Picture};
use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType, kCFBooleanFalse,
    kCFBooleanTrue,
};
use objc2_core_media::{
    CMFormatDescription, CMSampleBuffer, CMVideoFormatDescriptionGetH264ParameterSetAtIndex,
    kCMVideoCodecType_H264,
};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane,
    CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferPool,
    CVPixelBufferUnlockBaseAddress, kCVImageBufferColorPrimaries_ITU_R_709_2,
    kCVImageBufferTransferFunction_ITU_R_709_2, kCVImageBufferYCbCrMatrix_ITU_R_709_2,
    kCVPixelBufferPixelFormatTypeKey, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};
use objc2_video_toolbox::{
    VTCompressionSession, VTCopyVideoEncoderList, VTEncodeInfoFlags, VTSessionSetProperty,
    kVTCompressionPropertyKey_AllowFrameReordering, kVTCompressionPropertyKey_AverageBitRate,
    kVTCompressionPropertyKey_ColorPrimaries, kVTCompressionPropertyKey_ExpectedFrameRate,
    kVTCompressionPropertyKey_MaxFrameDelayCount, kVTCompressionPropertyKey_MaxKeyFrameInterval,
    kVTCompressionPropertyKey_ProfileLevel, kVTCompressionPropertyKey_RealTime,
    kVTCompressionPropertyKey_TransferFunction, kVTCompressionPropertyKey_YCbCrMatrix,
    kVTEncodeFrameOptionKey_ForceKeyFrame, kVTProfileLevel_H264_High_AutoLevel,
    kVTVideoEncoderList_CodecType, kVTVideoEncoderList_DisplayName, kVTVideoEncoderList_EncoderID,
    kVTVideoEncoderList_IsHardwareAccelerated,
    kVTVideoEncoderSpecification_EnableLowLatencyRateControl,
    kVTVideoEncoderSpecification_EncoderID,
};

use super::{check, dictionary, time};
use crate::{Codec, Encoder, Error, Packet, Settings, color, units};

/// The next picture that stands alone comes when it is asked for.
const FAR: i32 = i32::MAX;
/// What a picture that is lost on its way is tried again.
const TRIES: u32 = 3;

struct Known {
    name: String,
    id: CFRetained<CFString>,
    hardware: bool,
}

/// All that make H.264, hardware first.
fn known() -> Vec<Known> {
    let mut list = null();
    // SAFETY: a place for the list, which is ours to give back.
    let list = unsafe {
        if VTCopyVideoEncoderList(None, NonNull::from(&mut list)) != 0 {
            return Vec::new();
        }
        let Some(list) = NonNull::new(list.cast_mut()) else {
            return Vec::new();
        };
        let list: CFRetained<CFArray> = CFRetained::from_raw(list);
        CFRetained::cast_unchecked::<CFArray<CFDictionary<CFString, CFType>>>(list)
    };
    let h264 = i64::from(kCMVideoCodecType_H264);
    // SAFETY: the system's own names.
    let (codec, id, name, hardware) = unsafe {
        (
            kVTVideoEncoderList_CodecType,
            kVTVideoEncoderList_EncoderID,
            kVTVideoEncoderList_DisplayName,
            kVTVideoEncoderList_IsHardwareAccelerated,
        )
    };
    let mut all: Vec<Known> = list
        .iter()
        .filter(|about| {
            let codec = about.get(codec).and_then(|v| v.downcast::<CFNumber>().ok());
            codec.and_then(|c| c.as_i64()) == Some(h264)
        })
        .filter_map(|about| {
            let is = about
                .get(hardware)
                .and_then(|v| v.downcast::<CFBoolean>().ok());
            Some(Known {
                name: about.get(name)?.downcast::<CFString>().ok()?.to_string(),
                id: about.get(id)?.downcast().ok()?,
                hardware: is.is_some_and(|v| v.as_bool()),
            })
        })
        .collect();
    all.sort_by_key(|k| !k.hardware);
    all
}

pub fn encoders() -> Vec<(String, bool)> {
    known().into_iter().map(|k| (k.name, k.hardware)).collect()
}

pub fn encoder(
    settings: Settings,
    device: Option<&Device>,
    software: bool,
    failed: &[String],
) -> Result<Box<dyn Encoder>, Error> {
    // Pictures are in memory here.
    let _ = device;
    let mut why = Error("this Mac has no encoder of H.264".into());
    let all = known().into_iter();
    for known in all.filter(|k| !failed.contains(&k.name) && !(software && k.hardware)) {
        match System::new(known, settings) {
            Ok(encoder) => return Ok(Box::new(encoder)),
            Err(e) => why = e,
        }
    }
    Err(why)
}

/// A session of the system's, ended with this.
struct Session(CFRetained<VTCompressionSession>);

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: nothing is encoded any more.
        unsafe { self.0.invalidate() };
    }
}

impl Session {
    fn new(id: &CFString, (width, height): (u32, u32), quick: bool) -> Result<Self, Error> {
        let side = |v| i32::try_from(v).map_err(|_| Error("too large a picture".into()));
        let format =
            CFNumber::new_i32(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange.cast_signed());
        let mut session = null_mut();
        // SAFETY: the system's own names with values as it wants them, no
        // callback, and a place for the session, which is ours to give back.
        unsafe {
            let mut which: Vec<(&CFString, &CFType)> =
                vec![(kVTVideoEncoderSpecification_EncoderID, id)];
            if quick && let Some(yes) = kCFBooleanTrue {
                which.push((
                    kVTVideoEncoderSpecification_EnableLowLatencyRateControl,
                    yes,
                ));
            }
            let which = dictionary(&which);
            let from = dictionary(&[(kCVPixelBufferPixelFormatTypeKey, &*format)]);
            let status = VTCompressionSession::create(
                None,
                side(width)?,
                side(height)?,
                kCMVideoCodecType_H264,
                Some(which.as_opaque()),
                Some(from.as_opaque()),
                None,
                None,
                null_mut(),
                NonNull::from(&mut session),
            );
            check(status, "an encoder")?;
            let session = NonNull::new(session).ok_or(Error("no encoder".into()))?;
            Ok(Self(CFRetained::from_raw(session)))
        }
    }

    fn set(&self, key: &CFString, value: &CFType) -> Result<(), Error> {
        // SAFETY: a live session; it refuses values that it cannot use.
        let status = unsafe { VTSessionSetProperty(self.0.as_ref(), key, Some(value)) };
        check(status, "a setting")
    }

    fn set_rate(&self, bits: u32, frames: u32) -> Result<(), Error> {
        // SAFETY: the system's own names.
        let (rate, often) = unsafe {
            (
                kVTCompressionPropertyKey_AverageBitRate,
                kVTCompressionPropertyKey_ExpectedFrameRate,
            )
        };
        let _ = self.set(often, &CFNumber::new_i64(frames.into()));
        self.set(rate, &CFNumber::new_i64(bits.into()))
    }

    fn prepare(&self, settings: &Settings) -> Result<(), Error> {
        // SAFETY: the system's own names.
        unsafe {
            if let Some((yes, no)) = kCFBooleanTrue.zip(kCFBooleanFalse) {
                self.set(kVTCompressionPropertyKey_AllowFrameReordering, no)?;
                self.set(kVTCompressionPropertyKey_RealTime, yes)?;
            }
            self.set(
                kVTCompressionPropertyKey_MaxKeyFrameInterval,
                &CFNumber::new_i32(FAR),
            )?;
            self.set(
                kVTCompressionPropertyKey_YCbCrMatrix,
                kCVImageBufferYCbCrMatrix_ITU_R_709_2,
            )?;
            // Not every encoder knows these.
            for (key, value) in [
                (
                    kVTCompressionPropertyKey_ProfileLevel,
                    kVTProfileLevel_H264_High_AutoLevel,
                ),
                (
                    kVTCompressionPropertyKey_ColorPrimaries,
                    kCVImageBufferColorPrimaries_ITU_R_709_2,
                ),
                (
                    kVTCompressionPropertyKey_TransferFunction,
                    kCVImageBufferTransferFunction_ITU_R_709_2,
                ),
            ] {
                let _ = self.set(key, value);
            }
            let _ = self.set(
                kVTCompressionPropertyKey_MaxFrameDelayCount,
                &CFNumber::new_i32(0),
            );
        }
        self.set_rate(settings.bits_per_second, settings.frames_per_second)?;
        // SAFETY: a live session.
        check(unsafe { self.0.prepare_to_encode_frames() }, "an encoder")
    }
}

struct System {
    session: Session,
    name: String,
    hardware: bool,
    settings: Settings,
    /// How many pictures there were.
    count: i64,
    nv12: Vec<u8>,
}

impl System {
    fn new(known: Known, settings: Settings) -> Result<Self, Error> {
        let even = (color::even(settings.width), color::even(settings.height));
        let start = |quick| {
            let session = Session::new(&known.id, even, quick)?;
            session.prepare(&settings)?;
            Ok(session)
        };
        // Some have no way to be that quick.
        let session = start(true).or_else(|_: Error| start(false))?;
        Ok(Self {
            session,
            name: known.name,
            hardware: known.hardware,
            settings,
            count: 0,
            nv12: vec![0; color::nv12_size(even.0 as usize, even.1)],
        })
    }

    /// The picture that is ready in `nv12`, where the encoder takes it from.
    fn buffer(&self) -> Result<CFRetained<CVPixelBuffer>, Error> {
        let no = || Error("no room for a picture".into());
        let mut buffer = null_mut();
        // SAFETY: a live session's pool, and a place for the buffer, which is ours
        // to give back.
        let buffer: CFRetained<CVPixelBuffer> = unsafe {
            let pool = self.session.0.pixel_buffer_pool().ok_or_else(no)?;
            CVPixelBufferPool::create_pixel_buffer(None, &pool, NonNull::from(&mut buffer));
            CFRetained::from_raw(NonNull::new(buffer).ok_or_else(no)?)
        };
        let width = color::even(self.settings.width) as usize;
        let light = width * color::even(self.settings.height) as usize;
        let (light, colors) = self.nv12.split_at(light);
        let how = CVPixelBufferLockFlags(0);
        // SAFETY: the pool's buffers are of the size and the format that were asked
        // for: two planes, with rows of `width` bytes and what is between them,
        // which stay where they are for as long as it is locked.
        unsafe {
            check(CVPixelBufferLockBaseAddress(&buffer, how), "a picture")?;
            for (i, plane) in [light, colors].into_iter().enumerate() {
                let to = CVPixelBufferGetBaseAddressOfPlane(&buffer, i).cast::<u8>();
                let row = CVPixelBufferGetBytesPerRowOfPlane(&buffer, i);
                if to.is_null() || row < width {
                    CVPixelBufferUnlockBaseAddress(&buffer, how);
                    return Err(no());
                }
                for (y, from) in plane.chunks_exact(width).enumerate() {
                    to.add(y * row)
                        .copy_from_nonoverlapping(from.as_ptr(), width);
                }
            }
            CVPixelBufferUnlockBaseAddress(&buffer, how);
        }
        Ok(buffer)
    }

    /// `None` if the encoder let it fall.
    fn once(&mut self, buffer: &CVPixelBuffer, key: bool) -> Result<Option<Packet>, Error> {
        type Made = Option<Result<Option<Packet>, Error>>;
        let made: Arc<Mutex<Made>> = Arc::default();
        let put = made.clone();
        let done = RcBlock::new(
            move |status: i32, _: VTEncodeInfoFlags, sample: *mut CMSampleBuffer| {
                let packet = match check(status, "a picture") {
                    Err(e) => Err(e),
                    // SAFETY: null, or live while this runs.
                    Ok(()) => unsafe { sample.as_ref() }.map(packet).transpose(),
                };
                *put.lock().unwrap_or_else(PoisonError::into_inner) = Some(packet);
            },
        );
        let rate = i32::try_from(self.settings.frames_per_second.max(1)).unwrap_or(60);
        let (at, long) = (time(self.count, rate), time(1, rate));
        self.count += 1;
        // SAFETY: a live session and picture, the system's own names, and a block
        // that is there until the picture is complete, below.
        unsafe {
            let alone = kCFBooleanTrue
                .map(|yes| dictionary(&[(kVTEncodeFrameOptionKey_ForceKeyFrame, yes)]));
            let status = self.session.0.encode_frame_with_output_handler(
                buffer,
                at,
                long,
                alone
                    .as_deref()
                    .filter(|_| key)
                    .map(CFDictionary::as_opaque),
                null_mut(),
                RcBlock::as_ptr(&done),
            );
            check(status, "a picture")?;
            check(self.session.0.complete_frames(at), "a picture")?;
        }
        let made = made.lock().unwrap_or_else(PoisonError::into_inner).take();
        made.unwrap_or(Ok(None))
    }
}

/// The parameters that pictures which stand alone begin with.
fn parameters(format: &CMFormatDescription, to: &mut Vec<u8>) -> Result<(), Error> {
    let mut count = 0;
    let mut at = 0;
    while at == 0 || at < count {
        let (mut unit, mut size) = (null(), 0);
        // SAFETY: a live description, and places for what is told of it.
        let unit = unsafe {
            let status = CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
                format,
                at,
                &raw mut unit,
                &raw mut size,
                &raw mut count,
                null_mut(),
            );
            check(status, "the parameters")?;
            if unit.is_null() {
                return Err(Error("there are no parameters".into()));
            }
            // They belong to the description.
            std::slice::from_raw_parts(unit, size)
        };
        to.extend(units::START);
        to.extend(unit);
        at += 1;
    }
    Ok(())
}

/// What the encoder made, as other systems read it.
fn packet(sample: &CMSampleBuffer) -> Result<Packet, Error> {
    let none = || Error("a picture without data".into());
    // SAFETY: a live sample; there is room for all of its bytes.
    let (units, format) = unsafe {
        let data = sample.data_buffer().ok_or_else(none)?;
        let mut units = vec![0; data.data_length()];
        let to = NonNull::new(units.as_mut_ptr().cast()).ok_or_else(none)?;
        check(data.copy_data_bytes(0, units.len(), to), "a picture")?;
        (units, sample.format_description().ok_or_else(none)?)
    };
    let units = units::with_lengths(&units).ok_or_else(none)?;
    let key = units.iter().any(|u| units::kind(u) == units::ALONE);
    let mut data = Vec::new();
    if key {
        parameters(&format, &mut data)?;
    }
    for unit in units {
        data.extend(units::START);
        data.extend(unit);
    }
    Ok(Packet { data, key })
}

impl Encoder for System {
    fn codec(&self) -> Codec {
        Codec::H264
    }

    fn name(&self) -> String {
        self.name.clone()
    }

    fn hardware(&self) -> bool {
        self.hardware
    }

    fn set_rate(&mut self, bits_per_second: u32, frames_per_second: u32) {
        self.settings.bits_per_second = bits_per_second;
        self.settings.frames_per_second = frames_per_second;
        // What it does not take now stays as it was.
        let _ = self.session.set_rate(bits_per_second, frames_per_second);
    }

    fn encode(&mut self, picture: &Picture, key: bool) -> Result<Packet, Error> {
        let bitmap = picture
            .pixels
            .to_memory()
            .map_err(|e| Error(e.to_string()))?;
        if (bitmap.width, bitmap.height) != (self.settings.width, self.settings.height) {
            return Err(Error("a picture of another size".into()));
        }
        color::to_nv12(&bitmap, &mut self.nv12);
        let buffer = self.buffer()?;
        // To keep the rate an encoder may leave pictures out. Each is wanted here.
        for _ in 0..TRIES {
            if let Some(packet) = self.once(&buffer, key || self.count == 0)? {
                return Ok(packet);
            }
        }
        Err(Error("the encoder lets pictures fall".into()))
    }
}
