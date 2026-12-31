// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Turning what arrives into pictures, on a thread of its own: a slow picture
//! holds up neither the connection nor the window.

use std::{
    sync::mpsc::{Receiver, Sender, channel},
    thread,
};

use capture::{Device, Pixels};
use client::{Arrived, stats::Shown};
use session::timing::now_us;
use wire::remote::{Codec, StreamStarted};

/// What can be decoded in time is never this old. If more has piled up, going
/// on from a new key frame is quicker than catching up.
const TOO_OLD_US: i64 = 500_000;

pub enum Work {
    Stream(StreamStarted),
    Picture(Arrived),
}

/// What this computer can decode, as the device is told.
pub fn codecs(no_h264: bool) -> Vec<i32> {
    // Windows' decoder settles what kind of thread it is asked on, for good, and
    // the one that has the windows has to be of the other kind.
    let looks = || video::decoder(video::Codec::H264, 1280, 720, None, false).is_ok();
    let has = !no_h264 && thread::spawn(looks).join().unwrap_or(false);
    let h264 = has.then_some(Codec::H264);
    h264.into_iter()
        .chain([Codec::Tiles])
        .map(Into::into)
        .collect()
}

/// A picture that can be shown.
pub struct Decoded {
    pub display: u32,
    pub pixels: Pixels,
    /// When the graphics adapter is done with it, as its fence counts; 0: it
    /// is.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub done: u64,
    /// Its way so far; it is shown when it is shown.
    pub way: Shown,
}

pub enum Made {
    /// Decoding begins, with this decoder.
    Decoder {
        display: u32,
        name: String,
        hardware: bool,
    },
    Picture(Box<Decoded>),
    /// Nothing can go on without one, for this display.
    KeyFrameWanted(u32),
    Failed(String),
    /// H.264 cannot be decoded here after all, for this reason.
    NoH264(String),
}

/// Where the decoder leaves its pictures.
pub trait Bench: Send {
    /// The window's own adapter, if pictures can go from there to the window.
    fn device(&self) -> Option<&Device>;
    /// Called after each picture there; see [`Decoded::done`].
    #[cfg_attr(not(windows), allow(dead_code))]
    fn done(&mut self) -> Result<u64, String>;
}

/// Without an adapter in common: through memory.
pub struct Memory;

impl Bench for Memory {
    fn device(&self) -> Option<&Device> {
        None
    }

    fn done(&mut self) -> Result<u64, String> {
        Ok(0)
    }
}

/// Starts the thread, which ends when nobody sends work any more.
pub fn start(bench: Box<dyn Bench>, tell: impl Fn(Made) + Send + 'static) -> Sender<Work> {
    let (work, works) = channel();
    thread::spawn(move || decode(&works, bench, &tell));
    work
}

fn decode(works: &Receiver<Work>, mut bench: Box<dyn Bench>, tell: &impl Fn(Made)) {
    let mut stream: Option<StreamStarted> = None;
    let mut decoder: Option<Box<dyn video::Decoder>> = None;
    // Failed on the adapter: this stream is decoded in memory.
    let mut in_memory = false;
    let mut waiting_for_key = false;
    while let Ok(work) = works.recv() {
        let arrived = match work {
            Work::Stream(started) => {
                (stream, decoder, in_memory) = (Some(started), None, false);
                waiting_for_key = false;
                continue;
            }
            Work::Picture(arrived) => arrived,
        };
        let Some(stream) = &stream else { continue };
        if waiting_for_key && !arrived.frame.key {
            continue;
        }
        waiting_for_key = false;
        if !arrived.frame.key && now_us() - arrived.received_us > TOO_OLD_US {
            waiting_for_key = true;
            tell(Made::KeyFrameWanted(stream.display));
            continue;
        }
        let ready = match &mut decoder {
            Some(decoder) => decoder,
            none => {
                let codec = match stream.codec() {
                    Codec::H264 => video::Codec::H264,
                    Codec::Plain => video::Codec::Plain,
                    Codec::Tiles => video::Codec::Tiles,
                    Codec::Unspecified => {
                        tell(Made::Failed(
                            "This viewer cannot show what the device sends.".into(),
                        ));
                        continue;
                    }
                };
                let device = if in_memory { None } else { bench.device() };
                match video::decoder(codec, stream.width, stream.height, device, in_memory) {
                    Ok(made) => {
                        tell(Made::Decoder {
                            display: stream.display,
                            name: made.name(),
                            hardware: made.hardware(),
                        });
                        none.insert(made)
                    }
                    Err(e) if codec == video::Codec::H264 => {
                        tell(Made::NoH264(e.to_string()));
                        waiting_for_key = true;
                        continue;
                    }
                    Err(e) => {
                        tell(Made::Failed(format!("The picture cannot be shown: {e}.")));
                        continue;
                    }
                }
            }
        };
        let pixels = match ready.decode(&arrived.frame.data) {
            Ok(Some(pixels)) => pixels,
            Ok(None) => continue,
            Err(e) => {
                tracing::warn!(error = %e, decoder = ready.name(), "a picture was not decoded");
                // Once more with the other decoder, from a new beginning.
                in_memory |= ready.hardware();
                decoder = None;
                waiting_for_key = true;
                tell(Made::KeyFrameWanted(stream.display));
                continue;
            }
        };
        let done = match &pixels {
            Pixels::Memory(_) => 0,
            #[cfg(windows)]
            Pixels::Texture(_) => match bench.done() {
                Ok(done) => done,
                Err(e) => {
                    tell(Made::Failed(e));
                    continue;
                }
            },
        };
        tell(Made::Picture(Box::new(Decoded {
            display: stream.display,
            pixels,
            done,
            way: Shown::new(&arrived, now_us(), 0),
        })));
    }
    let _ = &mut bench;
}
