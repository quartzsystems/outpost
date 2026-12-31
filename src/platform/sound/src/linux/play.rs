// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Playing on the default output: the sound server moves it to another one when
//! that is the default.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI64, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use pollster::block_on;
use pulseaudio::{
    AsPlaybackSource,
    protocol::{
        PlaybackStreamParams,
        stream::{BufferAttr, StreamFlags},
    },
};

use super::{CHECK_EVERY, bytes, channels, failed, server, spec};
use crate::{Error, Queue, now_us};

/// No more than this is given to the server ahead.
const BUFFER: Duration = Duration::from_millis(30);
/// It asks for more in parts so large.
const PART: Duration = Duration::from_millis(10);
const AGAIN: Duration = Duration::from_millis(500);
/// How often it is looked whether it is over.
const LOOK_EVERY: Duration = Duration::from_millis(50);

/// Plays what is in a queue, for as long as it is there.
pub struct Player {
    over: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Player {
    /// Fails if there is no output now. One that goes later is waited for.
    pub fn open(queue: Arc<Mutex<Queue>>) -> Result<Self, Error> {
        let over = Arc::new(AtomicBool::new(false));
        let (say, said) = mpsc::channel();
        let ends = over.clone();
        let thread = thread::spawn(move || {
            while !ends.load(Ordering::Relaxed) {
                // Only the first time somebody waits for it.
                if let Err(e) = play(&queue, &ends, &say) {
                    let _ = say.send(Err(e));
                    thread::sleep(AGAIN);
                }
            }
        });
        let mut this = Self {
            over,
            thread: Some(thread),
        };
        match said.recv() {
            Ok(Ok(())) => Ok(this),
            Ok(Err(e)) => {
                this.end();
                Err(e)
            }
            Err(e) => Err(Error(e.to_string())),
        }
    }

    fn end(&mut self) {
        self.over.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.end();
    }
}

/// Until it is over, or the server is gone.
fn play(
    queue: &Arc<Mutex<Queue>>,
    over: &AtomicBool,
    say: &mpsc::Sender<Result<(), Error>>,
) -> Result<(), Error> {
    let what = failed("playing sound");
    let server = server()?;
    super::output(&server)?;
    // From the server to the ear, as it says.
    let latency_us = Arc::new(AtomicI64::new(
        i64::try_from(BUFFER.as_micros()).unwrap_or(0),
    ));
    let (from, ahead) = (queue.clone(), latency_us.clone());
    let mut samples = Vec::new();
    let fill = move |to: &mut [u8]| {
        samples.resize(to.len() / 2, 0);
        let ahead = ahead.load(Ordering::Relaxed);
        let mut queue = from.lock().unwrap_or_else(|p| p.into_inner());
        queue.pull(&mut samples, now_us(), ahead);
        for (to, sample) in to.as_chunks_mut::<2>().0.iter_mut().zip(&samples) {
            *to = sample.to_le_bytes();
        }
        samples.len() * 2
    };
    let params = PlaybackStreamParams {
        sample_spec: spec(),
        channel_map: channels(),
        buffer_attr: BufferAttr {
            max_length: u32::MAX,
            target_length: bytes(BUFFER),
            pre_buffering: 0,
            minimum_request_length: bytes(PART),
            ..BufferAttr::default()
        },
        flags: StreamFlags {
            adjust_latency: true,
            ..StreamFlags::default()
        },
        ..PlaybackStreamParams::default()
    };
    let stream = server.create_playback_stream(params, fill.as_playback_source());
    let stream = block_on(stream).map_err(&what)?;
    let _ = say.send(Ok(()));
    let mut waited = CHECK_EVERY;
    while !over.load(Ordering::Relaxed) {
        if waited >= CHECK_EVERY {
            waited = Duration::ZERO;
            // Fails as well once the server is gone.
            let timing = block_on(stream.timing_info()).map_err(&what)?;
            let waiting = (timing.write_offset - timing.read_offset).max(0);
            let there = waiting * 1_000_000 / i64::from(bytes(Duration::from_secs(1)));
            let sink = i64::try_from(timing.sink_usec).unwrap_or(0);
            latency_us.store(there + sink, Ordering::Relaxed);
        }
        thread::sleep(LOOK_EVERY);
        waited += LOOK_EVERY;
    }
    // The stream ends with the connection either way.
    let _ = block_on(stream.delete());
    Ok(())
}
