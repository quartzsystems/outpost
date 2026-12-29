// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What the device plays, heard here. Decoding and playing have threads of
//! their own: neither waits for the windows, nor they for it.

use std::{
    sync::{
        Arc, Mutex, MutexGuard,
        mpsc::{self, Sender},
    },
    thread,
};

use sound::{Piece, Player, Queue, Unpacker};
use wire::remote::SoundPart;

/// So many missing pieces in a row are hidden; more are a gap.
const HIDDEN: u64 = 3;

pub struct Hearing {
    parts: Sender<SoundPart>,
    queue: Arc<Mutex<Queue>>,
}

impl Hearing {
    /// Until it is dropped. `failed` is told why, if there is nothing to hear
    /// it with.
    pub fn begin(volume: f32, failed: impl FnOnce(String) + Send + 'static) -> Self {
        let (parts, come) = mpsc::channel::<SoundPart>();
        let queue = Arc::new(Mutex::new(Queue::default()));
        let this = Self {
            parts,
            queue: queue.clone(),
        };
        this.queue().set_volume(volume);
        thread::spawn(move || {
            let begun = Player::open(queue.clone()).and_then(|p| Ok((p, Unpacker::new()?)));
            let (_player, mut unpacker) = match begun {
                Ok(begun) => begun,
                Err(e) => return failed(e.0),
            };
            let mut last = None;
            while let Ok(part) = come.recv() {
                let missing = missing(last, &part);
                last = Some(part.number);
                let hidden = (0..missing).map(|_| unpacker.unpack(&[]));
                let mut all: Vec<_> = hidden.collect();
                all.push(unpacker.unpack(&part.data));
                let mut queue = queue.lock().unwrap_or_else(|p| p.into_inner());
                for samples in all.into_iter().flatten() {
                    let piece = Piece {
                        captured_us: part.captured_us,
                        samples,
                    };
                    queue.push(piece, part.after_silence);
                }
            }
        });
        this
    }

    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn take(&self, part: SoundPart) {
        let _ = self.parts.send(part);
    }

    pub fn set_volume(&self, volume: f32) {
        self.queue().set_volume(volume);
    }

    /// How long after it was played there it is heard here.
    pub fn delay_us(&self) -> Option<i64> {
        self.queue().delay_us()
    }
}

/// How many pieces are to be hidden before this one.
fn missing(last: Option<u64>, part: &SoundPart) -> u64 {
    let between = last.map_or(0, |last| part.number.saturating_sub(last + 1));
    if part.after_silence || between > HIDDEN {
        0
    } else {
        between
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_gaps_are_hidden() {
        let part = |number, after_silence| SoundPart {
            number,
            after_silence,
            ..SoundPart::default()
        };
        assert_eq!(missing(None, &part(9, false)), 0);
        assert_eq!(missing(Some(8), &part(9, false)), 0);
        assert_eq!(missing(Some(6), &part(9, false)), 2);
        assert_eq!(missing(Some(6), &part(9, true)), 0);
        assert_eq!(missing(Some(1), &part(9, false)), 0);
        // Another helper counts from the beginning.
        assert_eq!(missing(Some(9), &part(1, false)), 0);
    }
}
