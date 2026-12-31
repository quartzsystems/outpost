// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

use std::{
    ffi::c_void,
    ptr::{NonNull, null, null_mut},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use objc2_audio_toolbox::{
    AudioQueueAllocateBuffer, AudioQueueBufferRef, AudioQueueDispose, AudioQueueEnqueueBuffer,
    AudioQueueNewOutput, AudioQueueRef, AudioQueueStart, AudioQueueStop,
};
use objc2_core_audio_types::{
    AudioStreamBasicDescription, kAudioFormatFlagIsPacked, kAudioFormatFlagIsSignedInteger,
    kAudioFormatLinearPCM,
};

use crate::{CHANNELS, Error, PIECE, Queue, RATE, now_us};

/// So many are given to the system ahead, of half a piece each.
const BUFFERS: usize = 3;
const SAMPLES: usize = PIECE / 2;
/// From there to the ear, about.
const AHEAD_US: i64 = 40_000;

struct Filler {
    queue: Arc<Mutex<Queue>>,
    over: AtomicBool,
}

/// Plays what is in a queue, for as long as it is there.
pub struct Player {
    output: AudioQueueRef,
    filler: *const Filler,
}

// SAFETY: an audio queue may be used from any thread, and what fills it only
// has what every thread may use.
unsafe impl Send for Player {}

fn check(status: i32) -> Result<(), Error> {
    if status == 0 {
        Ok(())
    } else {
        Err(Error(format!("playing sound: the system says {status}")))
    }
}

/// # Safety
///
/// As the system calls it: with a [`Filler`] that is there, and a buffer of the
/// queue's that is free.
unsafe extern "C-unwind" fn fill(
    filler: *mut c_void,
    output: AudioQueueRef,
    buffer: AudioQueueBufferRef,
) {
    // SAFETY: as is asked for; a buffer has room for `SAMPLES`, which it was made
    // for.
    unsafe {
        let filler = &*filler.cast::<Filler>();
        if filler.over.load(Ordering::Relaxed) {
            return;
        }
        let samples = (*buffer).mAudioData.cast::<i16>().as_ptr();
        let samples = std::slice::from_raw_parts_mut(samples, SAMPLES);
        let mut queue = filler.queue.lock().unwrap_or_else(|p| p.into_inner());
        queue.pull(samples, now_us(), AHEAD_US);
        drop(queue);
        (*buffer).mAudioDataByteSize = (*buffer).mAudioDataBytesCapacity;
        // Refused only when it is over.
        AudioQueueEnqueueBuffer(output, buffer, 0, null());
    }
}

impl Player {
    /// Fails if there is no output now. One that goes later is waited for.
    #[allow(clippy::cast_possible_truncation)]
    pub fn open(queue: Arc<Mutex<Queue>>) -> Result<Self, Error> {
        let frame = (CHANNELS * size_of::<i16>()) as u32;
        let mut format = AudioStreamBasicDescription {
            mSampleRate: RATE.into(),
            mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked,
            mBytesPerPacket: frame,
            mFramesPerPacket: 1,
            mBytesPerFrame: frame,
            mChannelsPerFrame: CHANNELS as u32,
            mBitsPerChannel: 16,
            mReserved: 0,
        };
        let filler = Box::into_raw(Box::new(Filler {
            queue,
            over: AtomicBool::new(false),
        }));
        let mut this = Self {
            output: null_mut(),
            filler,
        };
        // SAFETY: the format is as it says, the filler is there for as long as the
        // queue, and there are places for what is made. Without a run loop the
        // queue has a thread of its own.
        unsafe {
            check(AudioQueueNewOutput(
                NonNull::from(&mut format),
                Some(fill),
                filler.cast(),
                None,
                None,
                0,
                NonNull::from(&mut this.output),
            ))?;
            for _ in 0..BUFFERS {
                let mut buffer = null_mut();
                check(AudioQueueAllocateBuffer(
                    this.output,
                    (SAMPLES * size_of::<i16>()) as u32,
                    NonNull::from(&mut buffer),
                ))?;
                fill(filler.cast(), this.output, buffer);
            }
            check(AudioQueueStart(this.output, null()))?;
        }
        Ok(this)
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        // SAFETY: the queue is this one's alone, if it was made. Once it is gone,
        // which it is at once, nobody else has the filler.
        unsafe {
            (*self.filler).over.store(true, Ordering::Relaxed);
            if !self.output.is_null() {
                AudioQueueStop(self.output, true);
                AudioQueueDispose(self.output, true);
            }
            drop(Box::from_raw(self.filler.cast_mut()));
        }
    }
}
