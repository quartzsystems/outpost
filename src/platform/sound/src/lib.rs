// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What a device plays, heard somewhere else: listening to its default output,
//! Opus on the way, and playing it there without falling behind.
//!
//! Always two channels at 48 kHz, in pieces of 20 ms.

mod codec;
#[cfg(target_os = "linux")]
mod linux;
mod queue;
#[cfg(windows)]
mod windows;

use std::{
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
    thread::sleep,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[cfg(target_os = "linux")]
pub use linux::{Player, can_listen, listen};
#[cfg(windows)]
pub use windows::{Player, can_listen, listen};

pub use codec::{Packer, Unpacker};
pub use queue::Queue;

pub const RATE: u32 = 48_000;
pub const CHANNELS: usize = 2;
/// Of both channels together, one after the other.
pub const PIECE: usize = 960 * CHANNELS;
pub const PIECE_TIME: Duration = Duration::from_millis(20);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Error(pub String);

/// 20 ms of sound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    /// When its beginning was played, in microseconds since 1970.
    pub captured_us: i64,
    pub samples: Vec<i16>,
}

impl Piece {
    /// Nothing can be heard: programs that play nothing often play zeros.
    pub fn is_silent(&self) -> bool {
        self.samples.iter().all(|s| s.unsigned_abs() <= 1)
    }
}

/// Somewhere sound comes from. It stays on the thread it is made on.
pub trait Source {
    /// The next piece, waiting so long for it. Nothing comes while nothing is
    /// played. After an error it is of no use any more: the output is gone, or
    /// another one now.
    fn next(&mut self, wait: Duration) -> Result<Option<Piece>, Error>;
}

fn now_us() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| i64::try_from(d.as_micros()).unwrap_or(i64::MAX))
}

#[cfg(not(any(windows, target_os = "linux")))]
const NOT_YET: &str = "sound cannot be heard on this system yet";

#[cfg(not(any(windows, target_os = "linux")))]
pub fn can_listen() -> Result<(), Error> {
    Err(Error(NOT_YET.into()))
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn listen() -> Result<Box<dyn Source>, Error> {
    Err(Error(NOT_YET.into()))
}

/// Plays what is in a queue, for as long as it is there.
#[cfg(not(any(windows, target_os = "linux")))]
pub struct Player;

#[cfg(not(any(windows, target_os = "linux")))]
impl Player {
    pub fn open(_queue: Arc<std::sync::Mutex<Queue>>) -> Result<Self, Error> {
        Err(Error(NOT_YET.into()))
    }
}

/// A device without any: it plays a tone while it is told to.
#[derive(Clone, Default)]
pub struct Pretend {
    plays: Arc<AtomicBool>,
    /// One for whoever listens.
    listens: Arc<()>,
}

impl Pretend {
    /// Whether it plays, which it does not at first.
    pub fn play(&self, on: bool) {
        self.plays.store(on, Ordering::Relaxed);
    }

    /// Whether anybody listens.
    pub fn is_heard(&self) -> bool {
        Arc::strong_count(&self.listens) > Arc::strong_count(&self.plays)
    }

    pub fn listen(&self) -> Box<dyn Source> {
        Box::new(Tone {
            plays: Arc::downgrade(&self.plays),
            _listens: self.listens.clone(),
            due: Instant::now(),
            count: 0,
        })
    }
}

struct Tone {
    plays: Weak<AtomicBool>,
    _listens: Arc<()>,
    due: Instant,
    count: usize,
}

impl Source for Tone {
    fn next(&mut self, wait: Duration) -> Result<Option<Piece>, Error> {
        let left = self.due.saturating_duration_since(Instant::now());
        let plays = self
            .plays
            .upgrade()
            .is_some_and(|p| p.load(Ordering::Relaxed));
        if left > wait || !plays {
            sleep(wait.min(PIECE_TIME));
            return Ok(None);
        }
        sleep(left);
        self.due = (self.due + PIECE_TIME).max(Instant::now());
        let from = self.count * PIECE / CHANNELS;
        self.count += 1;
        Ok(Some(Piece {
            captured_us: now_us(),
            samples: tone(from),
        }))
    }
}

/// A piece of a tone of 1 kHz, which begins with this sample.
#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
fn tone(from: usize) -> Vec<i16> {
    let at = |i: usize| {
        // Repeats after a millisecond.
        let turn = (i % 48) as f32 / 48.0 * std::f32::consts::TAU;
        (turn.sin() * 8000.0) as i16
    };
    let frames = from..from + PIECE / CHANNELS;
    frames.flat_map(|i| [at(i); CHANNELS]).collect()
}
