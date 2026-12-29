// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Listening to all that the default output plays, before its volume.

use std::{
    thread::sleep,
    time::{Duration, Instant},
};

use windows::Win32::{
    Media::Audio::{
        AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
        AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioCaptureClient,
        IAudioClient,
    },
    System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
};

use super::{Com, Outputs, client, failed, format};
use crate::{CHANNELS, Error, PIECE, PIECE_TIME, Piece, RATE, Source, now_us};

/// How much Windows keeps for us, in 100 ns.
const BUFFER: i64 = 2_000_000;
/// Nothing is there for longer before it is taken.
const OLDEST_US: i64 = 250_000;
/// How often it is looked whether there is something.
const LOOK_EVERY: Duration = Duration::from_millis(4);
/// And whether another output is the default one now.
const CHECK_EVERY: Duration = Duration::from_secs(1);
/// After so long without anything new, a piece is not waited for to be whole.
const ENDS_AFTER: Duration = Duration::from_millis(40);

/// Whether there is an output to listen to.
pub fn can_listen() -> Result<(), Error> {
    let _com = Com::enter();
    Outputs::new()?.default().map(drop)
}

/// Listens to the default output.
pub fn listen() -> Result<Box<dyn Source>, Error> {
    let com = Com::enter();
    let outputs = Outputs::new()?;
    let (device, id) = outputs.default()?;
    let client = client(&device)?;
    // SAFETY: live interfaces; the format is a live structure that is read
    // during the call.
    let capture = unsafe {
        client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK
                    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                BUFFER,
                0,
                &format(),
                None,
            )
            .map_err(failed("listening to the sound output"))?;
        let capture = client.GetService().map_err(failed("listening"))?;
        client.Start().map_err(failed("listening"))?;
        capture
    };
    Ok(Box::new(Loopback {
        capture,
        client,
        outputs,
        id,
        checked: Instant::now(),
        came: Instant::now(),
        begins_us: 0,
        samples: Vec::new(),
        _com: com,
    }))
}

struct Loopback {
    capture: IAudioCaptureClient,
    client: IAudioClient,
    outputs: Outputs,
    /// Which output it is.
    id: String,
    checked: Instant,
    /// When there was last something.
    came: Instant,
    /// When the first of these was played.
    begins_us: i64,
    samples: Vec<i16>,
    /// The last to go.
    _com: Com,
}

impl Loopback {
    /// Takes whatever there is.
    fn take(&mut self) -> Result<(), Error> {
        let lost = failed("the sound output is gone");
        // SAFETY: live interfaces. What `GetBuffer` points to has as many
        // frames as it says, in the format that was asked for, until it is
        // given back.
        unsafe {
            while self.capture.GetNextPacketSize().map_err(&lost)? > 0 {
                let (mut data, mut frames, mut flags, mut at) = (std::ptr::null_mut(), 0, 0, 0);
                self.capture
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut at))
                    .map_err(&lost)?;
                if self.samples.is_empty() {
                    let lasts = i64::from(frames) * 1_000_000 / i64::from(RATE);
                    self.begins_us = now_us() - age_us(at).unwrap_or(lasts);
                }
                let count = frames as usize * CHANNELS;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0.cast_unsigned() != 0 || data.is_null() {
                    self.samples.resize(self.samples.len() + count, 0);
                } else {
                    let there = std::slice::from_raw_parts(data.cast::<i16>(), count);
                    self.samples.extend_from_slice(there);
                }
                self.capture.ReleaseBuffer(frames).map_err(&lost)?;
                self.came = Instant::now();
            }
        }
        Ok(())
    }
}

/// How long ago that was by the performance counter, which `at` has in 100 ns.
/// Some drivers count from somewhere else, which says nothing.
fn age_us(at: u64) -> Option<i64> {
    let (mut now, mut each_second) = (0, 0);
    // SAFETY: both only write one number to a live variable.
    let done = unsafe {
        QueryPerformanceCounter(&mut now).and_then(|()| QueryPerformanceFrequency(&mut each_second))
    };
    if done.is_err() || each_second <= 0 {
        return None;
    }
    let now = i128::from(now) * 10_000_000 / i128::from(each_second);
    let age = (now - i128::from(at)) / 10;
    let age = i64::try_from(age).ok()?;
    (0..OLDEST_US).contains(&age).then_some(age)
}

impl Source for Loopback {
    fn next(&mut self, wait: Duration) -> Result<Option<Piece>, Error> {
        let until = Instant::now() + wait;
        loop {
            if self.checked.elapsed() > CHECK_EVERY {
                self.checked = Instant::now();
                if self.outputs.default()?.1 != self.id {
                    return Err(Error("another sound output is used now".into()));
                }
            }
            if self.samples.len() < PIECE {
                self.take()?;
            }
            if !self.samples.is_empty() && self.came.elapsed() > ENDS_AFTER {
                let whole = self.samples.len().next_multiple_of(PIECE);
                self.samples.resize(whole, 0);
            }
            if self.samples.len() >= PIECE {
                let samples = self.samples.drain(..PIECE).collect();
                let captured_us = self.begins_us;
                self.begins_us += i64::try_from(PIECE_TIME.as_micros()).unwrap_or(0);
                return Ok(Some(Piece {
                    captured_us,
                    samples,
                }));
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            sleep(left.min(LOOK_EVERY));
        }
    }
}

impl Drop for Loopback {
    fn drop(&mut self) {
        // SAFETY: a live interface.
        let _ = unsafe { self.client.Stop() };
    }
}
