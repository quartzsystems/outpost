// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What has arrived and is yet to be played: enough of it that small delays on
//! the way are not heard, and never so much that the picture is far ahead.

use std::collections::VecDeque;

use crate::{CHANNELS, PIECE, Piece};

/// Samples of both channels for so many milliseconds.
const fn ms(ms: usize) -> usize {
    ms * 48 * CHANNELS
}

/// So much has to be there before it is played,
const FIRST: usize = ms(40);
/// or so much, once it ran out before the next came,
const MOST_FIRST: usize = ms(80);
/// and when there is so much more, the oldest is left out.
const ABOVE: usize = ms(60);

pub struct Queue {
    pieces: VecDeque<Piece>,
    /// How much of the first one was played.
    played: usize,
    playing: bool,
    first: usize,
    /// It ran out while it was played.
    ran_out: bool,
    volume: f32,
    delay_us: Option<i64>,
}

impl Default for Queue {
    fn default() -> Self {
        Self {
            pieces: VecDeque::new(),
            played: 0,
            playing: false,
            first: FIRST,
            ran_out: false,
            volume: 1.0,
            delay_us: None,
        }
    }
}

impl Queue {
    /// From 0 to 1.
    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 1.0);
    }

    fn len(&self) -> usize {
        (self.pieces.len() * PIECE).saturating_sub(self.played)
    }

    /// `after_silence`: nothing was played before it, so nothing was missing.
    pub fn push(&mut self, piece: Piece, after_silence: bool) {
        if piece.samples.len() != PIECE {
            return;
        }
        if std::mem::take(&mut self.ran_out) && !after_silence {
            self.first = (self.first + ms(20)).min(MOST_FIRST);
        }
        self.pieces.push_back(piece);
        if self.len() > self.first + ABOVE {
            while self.len() > self.first {
                self.pieces.pop_front();
                self.played = 0;
            }
        }
    }

    /// Fills `to` with what is played now, `ahead_us` before it is heard.
    #[allow(clippy::cast_possible_truncation)]
    pub fn pull(&mut self, to: &mut [i16], now_us: i64, ahead_us: i64) {
        if !self.playing && self.len() < self.first {
            to.fill(0);
            return;
        }
        self.playing = true;
        if let Some(piece) = self.pieces.front() {
            let into = (self.played / CHANNELS) as i64 * 1_000_000 / i64::from(crate::RATE);
            self.delay_us = Some(now_us + ahead_us - piece.captured_us - into);
        }
        for sample in to {
            let Some(piece) = self.pieces.front() else {
                // To its end, but nothing was there to go on with.
                *sample = 0;
                (self.playing, self.ran_out) = (false, true);
                continue;
            };
            // As loudness is heard: half is about half.
            let volume = self.volume * self.volume;
            *sample = (f32::from(piece.samples[self.played]) * volume) as i16;
            self.played += 1;
            if self.played == PIECE {
                self.pieces.pop_front();
                self.played = 0;
            }
        }
    }

    /// How long after it was played there the latest was heard here.
    pub fn delay_us(&self) -> Option<i64> {
        self.delay_us.filter(|_| self.playing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece(value: i16, captured_us: i64) -> Piece {
        Piece {
            captured_us,
            samples: vec![value; PIECE],
        }
    }

    /// The next 10 ms.
    fn next(queue: &mut Queue) -> i16 {
        let mut to = [7; PIECE / 2];
        queue.pull(&mut to, 100_000, 10_000);
        assert!(to.iter().all(|s| *s == to[0]));
        to[0]
    }

    #[test]
    fn it_begins_once_there_is_enough_and_goes_on_in_order() {
        let mut queue = Queue::default();
        queue.push(piece(1, 50_000), true);
        assert_eq!(next(&mut queue), 0);
        queue.push(piece(2, 70_000), false);
        assert_eq!([(); 2].map(|()| next(&mut queue)), [1, 1]);
        assert_eq!(queue.delay_us(), Some(50_000));
        assert_eq!([(); 3].map(|()| next(&mut queue)), [2, 2, 0]);
        assert_eq!(queue.delay_us(), None);
        // After silence it is as at first.
        queue.push(piece(3, 0), true);
        queue.push(piece(4, 0), false);
        assert_eq!(next(&mut queue), 3);
    }

    #[test]
    fn after_a_gap_there_is_more_to_go_on_with() {
        let mut queue = Queue::default();
        let mut value = 0;
        let mut begins_with = Vec::new();
        for _ in 0..5 {
            let mut pieces = 0;
            while next(&mut queue) == 0 {
                value += 1;
                pieces += 1;
                queue.push(piece(value, 0), value == 1);
            }
            begins_with.push(pieces);
            while next(&mut queue) != 0 {}
        }
        assert_eq!(begins_with, [2, 3, 4, 4, 4]);
    }

    #[test]
    fn it_never_falls_far_behind() {
        let mut queue = Queue::default();
        for value in 1..=100 {
            queue.push(piece(value, 0), value == 1);
            assert!(queue.len() <= ms(100));
        }
        let first = next(&mut queue);
        assert!(first >= 95, "{first}");
    }

    #[test]
    fn it_is_as_loud_as_it_is_to_be() {
        let mut queue = Queue::default();
        for _ in 0..3 {
            queue.push(piece(1000, 0), false);
        }
        queue.set_volume(0.5);
        assert_eq!(next(&mut queue), 250);
        queue.set_volume(0.0);
        assert_eq!(next(&mut queue), 0);
        queue.set_volume(9.0);
        assert_eq!(next(&mut queue), 1000);
    }
}
