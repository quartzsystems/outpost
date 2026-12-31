// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What a system says it plays, bit by bit, cut into pieces.

use std::{
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

use crate::{Error, PIECE, PIECE_TIME, Piece, Source};

/// How often it is looked whether it is still the right output.
const CHECK_EVERY: Duration = Duration::from_secs(1);
/// After so long without anything new, a piece is not waited for to be whole.
const ENDS_AFTER: Duration = Duration::from_millis(40);

/// When its end was played, and the samples.
pub type Bit = (i64, Vec<i16>);

pub struct Bits {
    bits: Receiver<Bit>,
    /// Fails if they are of no use any more. It holds what they come from.
    check: Box<dyn FnMut() -> Result<(), Error>>,
    checked: Instant,
    /// When there was last something.
    came: Instant,
    /// See [`ENDS_AFTER`].
    ends_after: Duration,
    /// When the first of these was played.
    begins_us: i64,
    samples: Vec<i16>,
}

impl Bits {
    pub fn source(
        bits: Receiver<Bit>,
        check: impl FnMut() -> Result<(), Error> + 'static,
    ) -> Box<Self> {
        Box::new(Self {
            bits,
            check: Box::new(check),
            checked: Instant::now(),
            came: Instant::now(),
            ends_after: ENDS_AFTER,
            begins_us: 0,
            samples: Vec::new(),
        })
    }
}

/// So many samples last for so long.
fn lasts_us(samples: usize) -> i64 {
    let piece = i64::try_from(PIECE_TIME.as_micros()).unwrap_or(0);
    i64::try_from(samples).unwrap_or(0) * piece / PIECE as i64
}

impl Source for Bits {
    fn next(&mut self, wait: Duration) -> Result<Option<Piece>, Error> {
        let until = Instant::now() + wait;
        loop {
            if self.checked.elapsed() > CHECK_EVERY {
                self.checked = Instant::now();
                (self.check)()?;
            }
            if !self.samples.is_empty() && self.came.elapsed() > self.ends_after {
                let whole = self.samples.len().next_multiple_of(PIECE);
                self.samples.resize(whole, 0);
            }
            if self.samples.len() >= PIECE {
                let samples = self.samples.drain(..PIECE).collect();
                let captured_us = self.begins_us;
                self.begins_us += lasts_us(PIECE);
                return Ok(Some(Piece {
                    captured_us,
                    samples,
                }));
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            match self.bits.recv_timeout(left.min(self.ends_after)) {
                Ok((at, samples)) => {
                    if self.samples.is_empty() {
                        self.begins_us = at - lasts_us(samples.len());
                    }
                    self.samples.extend(samples);
                    self.came = Instant::now();
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(Error("the sound output is gone".into()));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::mpsc;

    use super::*;

    #[test]
    fn bits_become_whole_pieces() {
        let (say, bits) = mpsc::channel();
        // However late a busy computer wakes this up, nothing ends by itself yet.
        let mut source = Bits::source(bits, || Ok(()));
        source.ends_after = Duration::from_secs(3600);
        let short = Duration::from_millis(5);
        let long = Duration::from_secs(10);
        assert_eq!(source.next(short).unwrap(), None);
        say.send((10_000, vec![1; PIECE / 2])).unwrap();
        assert_eq!(source.next(short).unwrap(), None);
        say.send((20_000, vec![2; PIECE])).unwrap();
        let piece = source.next(long).unwrap().unwrap();
        assert_eq!((piece.captured_us, piece.samples.len()), (0, PIECE));
        assert_eq!((piece.samples[0], piece.samples[PIECE - 1]), (1, 2));
        // The rest is played out once nothing follows.
        source.ends_after = short;
        let piece = source.next(long).unwrap().unwrap();
        assert_eq!(piece.captured_us, 20_000);
        assert_eq!((piece.samples[0], piece.samples[PIECE - 1]), (2, 0));
        drop(say);
        assert!(source.next(long).is_err());
    }
}
