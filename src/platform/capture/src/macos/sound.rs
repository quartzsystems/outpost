// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What a Mac plays. It comes from ScreenCaptureKit as well, and needs the same
//! to be allowed.

use std::{
    mem::offset_of,
    ptr::{NonNull, null_mut},
    sync::Arc,
};

use objc2::AnyThread;
use objc2_core_audio_types::{AudioBuffer, AudioBufferList};
use objc2_core_foundation::CFRetained;
use objc2_core_media::{CMBlockBuffer, CMSampleBuffer};
use objc2_foundation::NSArray;
use objc2_screen_capture_kit::{SCContentFilter, SCStreamOutputType};

use super::{
    content, display_of,
    places::place_of,
    stream::{Frames, Stream, how},
};
use crate::Error;

/// As sound is handed over: how often in a second, and for how many ears.
const RATE: isize = 48_000;
const CHANNELS: usize = 2;

/// All that this Mac plays, for as long as this is there.
pub struct Sound {
    stream: Stream,
    ended: Arc<Frames>,
}

impl Sound {
    /// `hear` is given what was just played, 48,000 times a second one sample for
    /// the left and one for the right.
    pub fn listen(hear: impl Fn(&[i16]) + Send + Sync + 'static) -> Result<Self, Error> {
        let there = content()?;
        let on = display_of(&there, place_of(0)?.raw)?;
        let ended = Arc::new(Frames::default());
        let end = ended.clone();
        // SAFETY: a display of the system's and no windows; the rest only writes
        // down what is wanted.
        let (filter, how) = unsafe {
            let filter = SCContentFilter::initWithDisplay_excludingWindows(
                SCContentFilter::alloc(),
                &on,
                &NSArray::new(),
            );
            // Pictures come as well unless they are not taken; the smallest.
            let how = how((2, 2), false);
            how.setCapturesAudio(true);
            how.setSampleRate(RATE);
            how.setChannelCount(CHANNELS.cast_signed());
            (filter, how)
        };
        let stream = Stream::begin(
            &filter,
            &how,
            SCStreamOutputType::Audio,
            Box::new(move |sample| {
                if let Some(samples) = samples(sample) {
                    hear(&samples);
                }
            }),
            Box::new(move |why| end.end(why)),
        )?;
        Ok(Self { stream, ended })
    }

    /// Fails once there is nothing to hear any more.
    pub fn check(&self) -> Result<(), Error> {
        let _ = &self.stream;
        self.ended.next(std::time::Duration::ZERO).map(drop)
    }
}

/// As [`AudioBufferList`], with room for one for each ear.
#[repr(C)]
struct Buffers {
    count: u32,
    each: [AudioBuffer; CHANNELS],
}

const _: () = assert!(offset_of!(Buffers, each) == offset_of!(AudioBufferList, mBuffers));

#[allow(clippy::cast_possible_truncation)]
fn whole(v: f32) -> i16 {
    (v.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16
}

/// They come as fractions, each ear's by itself or both together.
fn samples(sample: &CMSampleBuffer) -> Option<Vec<i16>> {
    let none = || AudioBuffer {
        mNumberChannels: 0,
        mDataByteSize: 0,
        mData: null_mut(),
    };
    let mut buffers = Buffers {
        count: 0,
        each: [none(), none()],
    };
    let mut held: *mut CMBlockBuffer = null_mut();
    // SAFETY: a live sample, room for as much as is said, and a place for what
    // holds the data, which is ours to give back.
    let held: CFRetained<CMBlockBuffer> = unsafe {
        let status = sample.audio_buffer_list_with_retained_block_buffer(
            null_mut(),
            (&raw mut buffers).cast(),
            size_of::<Buffers>(),
            None,
            None,
            0,
            &raw mut held,
        );
        let held = CFRetained::from_raw(NonNull::new(held)?);
        if status != 0 {
            return None;
        }
        held
    };
    let read = |b: &AudioBuffer| {
        let count = b.mDataByteSize as usize / size_of::<f32>();
        // SAFETY: the buffer has so many bytes for as long as `held` is there.
        let all = (!b.mData.is_null())
            .then(|| unsafe { std::slice::from_raw_parts(b.mData.cast::<f32>(), count) });
        all.unwrap_or_default().iter().map(|v| whole(*v))
    };
    let [left, right] = &buffers.each;
    let samples = match (buffers.count, left.mNumberChannels) {
        (1, 2) => read(left).collect(),
        (1, _) => read(left).flat_map(|v| [v, v]).collect(),
        (_, _) => read(left)
            .zip(read(right))
            .flat_map(|(l, r)| [l, r])
            .collect(),
    };
    drop(held);
    Some(samples)
}
