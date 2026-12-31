// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! ScreenCaptureKit, which hands over a picture whenever something changed.

use std::{
    sync::{Arc, Condvar, Mutex, PoisonError, mpsc},
    time::Duration,
};

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::{
    AnyThread, DefinedClass, define_class, msg_send, rc::Retained, runtime::ProtocolObject,
};
use objc2_core_graphics::kCGColorSpaceSRGB;
use objc2_core_media::{CMSampleBuffer, CMTime, CMTimeFlags};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow,
    CVPixelBufferGetHeight, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress,
    CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress, kCVPixelFormatType_32BGRA,
    kCVReturnSuccess,
};
use objc2_foundation::{NSError, NSObject, NSObjectProtocol};
use objc2_screen_capture_kit::{
    SCContentFilter, SCStream, SCStreamConfiguration, SCStreamDelegate, SCStreamOutput,
    SCStreamOutputType,
};

use super::{PATIENCE, said};
use crate::{Bitmap, Error, Picture, Pixels, now_us};

/// The newest picture. One that nobody has taken is replaced.
#[derive(Default)]
pub struct Frames(Mutex<Newest>, Condvar);

#[derive(Default)]
struct Newest {
    picture: Option<Picture>,
    ended: Option<String>,
}

impl Frames {
    pub fn put(&self, picture: Picture) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .picture = Some(picture);
        self.1.notify_all();
    }

    pub fn end(&self, why: String) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).ended = Some(why);
        self.1.notify_all();
    }

    /// Waits so long for one.
    pub fn next(&self, wait: Duration) -> Result<Option<Picture>, Error> {
        let newest = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let nothing = |n: &mut Newest| n.picture.is_none() && n.ended.is_none();
        let waited = self.1.wait_timeout_while(newest, wait, nothing);
        let (mut newest, _) = waited.unwrap_or_else(PoisonError::into_inner);
        if let Some(why) = &newest.ended {
            return Err(Error::Lost(why.clone()));
        }
        Ok(newest.picture.take())
    }
}

/// Copies a picture out of the system's memory.
///
/// # Safety
///
/// There are `height` rows, each `row` bytes after the last, with four bytes
/// for each pixel.
pub unsafe fn copied(base: *const u8, width: usize, height: usize, row: usize) -> Option<Bitmap> {
    let (w, h) = (u32::try_from(width).ok()?, u32::try_from(height).ok()?);
    if base.is_null() || w == 0 || h == 0 {
        return None;
    }
    let mut bitmap = Bitmap::new(w, h);
    // SAFETY: as is asked for; the last row may end with its pixels.
    let bytes = unsafe { std::slice::from_raw_parts(base, row * (height - 1) + width * 4) };
    let to = bitmap.data.chunks_exact_mut(width * 4);
    for (to, from) in to.zip(bytes.chunks(row)) {
        to.copy_from_slice(&from[..width * 4]);
    }
    Some(bitmap)
}

fn read(from: &CVPixelBuffer) -> Option<Bitmap> {
    let only_read = CVPixelBufferLockFlags::ReadOnly;
    // SAFETY: a live buffer in the format that was asked for, which has its rows
    // for as long as it is locked.
    unsafe {
        if CVPixelBufferLockBaseAddress(from, only_read) != kCVReturnSuccess {
            return None;
        }
        let bitmap = copied(
            CVPixelBufferGetBaseAddress(from).cast(),
            CVPixelBufferGetWidth(from),
            CVPixelBufferGetHeight(from),
            CVPixelBufferGetBytesPerRow(from),
        );
        CVPixelBufferUnlockBaseAddress(from, only_read);
        bitmap
    }
}

pub fn picture(bitmap: Bitmap) -> Picture {
    let now = now_us();
    Picture {
        width: bitmap.width,
        height: bitmap.height,
        changed_us: now,
        captured_us: now,
        pixels: Pixels::Memory(Arc::new(bitmap)),
    }
}

/// What is done with what comes, and with why it ended.
struct Takes {
    kind: SCStreamOutputType,
    sample: Sampled,
    ended: Box<dyn Fn(String) + Send + Sync>,
}

type Sampled = Box<dyn Fn(&CMSampleBuffer) + Send + Sync>;

define_class!(
    // SAFETY: an object as any other, that adds nothing to its class's rules.
    #[unsafe(super(NSObject))]
    #[ivars = Takes]
    struct Taker;

    // SAFETY: it has nothing of its own to say.
    unsafe impl NSObjectProtocol for Taker {}

    // SAFETY: the method is as the protocol has it.
    unsafe impl SCStreamOutput for Taker {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn output(&self, _: &SCStream, sample: &CMSampleBuffer, kind: SCStreamOutputType) {
            if kind == self.ivars().kind {
                (self.ivars().sample)(sample);
            }
        }
    }

    // SAFETY: as above.
    unsafe impl SCStreamDelegate for Taker {
        #[unsafe(method(stream:didStopWithError:))]
        fn stopped(&self, _: &SCStream, error: &NSError) {
            (self.ivars().ended)(error.localizedDescription().to_string());
        }
    }
);

impl Taker {
    fn new(takes: Takes) -> Retained<Self> {
        let this = Self::alloc().set_ivars(takes);
        // SAFETY: an object is begun with this.
        unsafe { msg_send![super(this), init] }
    }
}

/// What ScreenCaptureKit hands over, until this is dropped.
pub struct Stream {
    stream: Retained<SCStream>,
    _taker: Retained<Taker>,
}

/// So often in a second at most.
const RATE: i32 = 60;

/// How a stream of pictures is to be.
pub fn how((width, height): (u32, u32), cursor: bool) -> Retained<SCStreamConfiguration> {
    // SAFETY: all of these only write down what is wanted.
    unsafe {
        let how = SCStreamConfiguration::new();
        how.setWidth(width as usize);
        how.setHeight(height as usize);
        how.setPixelFormat(kCVPixelFormatType_32BGRA);
        how.setShowsCursor(cursor);
        how.setMinimumFrameInterval(CMTime {
            value: 1,
            timescale: RATE,
            flags: CMTimeFlags::Valid,
            epoch: 0,
        });
        how.setQueueDepth(4);
        how.setColorSpaceName(kCGColorSpaceSRGB);
        how
    }
}

impl Stream {
    pub fn begin(
        filter: &SCContentFilter,
        how: &SCStreamConfiguration,
        kind: SCStreamOutputType,
        sample: Sampled,
        ended: Box<dyn Fn(String) + Send + Sync>,
    ) -> Result<Self, Error> {
        let taker = Taker::new(Takes {
            kind,
            sample,
            ended,
        });
        let queue = DispatchQueue::new("systems.quartz.outpost.capture", None);
        // SAFETY: all of these are live, and the stream keeps what it needs; the
        // taker works on any thread.
        let stream = unsafe {
            let stream = SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                filter,
                how,
                Some(ProtocolObject::from_ref(&*taker)),
            );
            stream
                .addStreamOutput_type_sampleHandlerQueue_error(
                    ProtocolObject::from_ref(&*taker),
                    kind,
                    Some(&queue),
                )
                .map_err(|e| Error::Failed(e.localizedDescription().to_string()))?;
            stream
        };
        let this = Self {
            stream,
            _taker: taker,
        };
        let (tell, told) = mpsc::channel();
        let done = RcBlock::new(move |e: *mut NSError| {
            let _ = tell.send(if e.is_null() { Ok(()) } else { Err(said(e)) });
        });
        // SAFETY: the block takes what the system gives it, on any thread.
        unsafe { this.stream.startCaptureWithCompletionHandler(Some(&done)) };
        match told.recv_timeout(PATIENCE) {
            Ok(Ok(())) => Ok(this),
            Ok(Err(e)) => Err(Error::Failed(e)),
            Err(_) => Err(Error::Failed("the system does not begin".into())),
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: a live stream. If it has ended already it says so, to nobody.
        unsafe { self.stream.stopCaptureWithCompletionHandler(None) };
    }
}

/// A stream of pictures.
pub struct Pictures {
    _stream: Stream,
    frames: Arc<Frames>,
}

impl Pictures {
    pub fn start(filter: &SCContentFilter, size: (u32, u32), cursor: bool) -> Result<Self, Error> {
        let frames = Arc::new(Frames::default());
        let (put, end) = (frames.clone(), frames.clone());
        let stream = Stream::begin(
            filter,
            &how(size, cursor),
            SCStreamOutputType::Screen,
            Box::new(move |sample| {
                // SAFETY: a live sample. One without a picture says that nothing has
                // changed.
                let buffer = unsafe { sample.image_buffer() };
                if let Some(bitmap) = buffer.and_then(|b| read(&b)) {
                    put.put(picture(bitmap));
                }
            }),
            Box::new(move |why| end.end(why)),
        )?;
        Ok(Self {
            _stream: stream,
            frames,
        })
    }

    pub fn frames(&self) -> &Frames {
        &self.frames
    }
}
