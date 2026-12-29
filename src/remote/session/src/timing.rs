// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Clocks and measuring. All times are microseconds since 1970 by the clock of
//! the machine that took them.

use std::{
    collections::VecDeque,
    time::{SystemTime, UNIX_EPOCH},
};

/// This machine's clock.
pub fn now_us() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_micros()).ok())
        .unwrap_or(0)
}

/// How far the device's clock is ahead of the viewer's, from questions and
/// their answers. The quickest of the latest is the truest: what delays an
/// answer delays it on one way only.
#[derive(Debug, Default)]
pub struct Clock {
    /// Round trip and difference.
    asked: VecDeque<(i64, i64)>,
}

impl Clock {
    const KEPT: usize = 32;

    /// An answer: when it was asked and arrived by our clock, and answered by
    /// theirs.
    pub fn answered(&mut self, asked: i64, theirs: i64, arrived: i64) {
        let round = arrived - asked;
        if round < 0 {
            return;
        }
        if self.asked.len() == Self::KEPT {
            self.asked.pop_front();
        }
        self.asked.push_back((round, theirs - (asked + round / 2)));
    }

    fn best(&self) -> Option<(i64, i64)> {
        self.asked.iter().copied().min_by_key(|(round, _)| *round)
    }

    /// The quickest round trip there was lately.
    pub fn round_trip(&self) -> Option<i64> {
        self.best().map(|(round, _)| round)
    }

    /// A time of theirs by our clock.
    pub fn ours(&self, theirs: i64) -> Option<i64> {
        self.best().map(|(_, ahead)| theirs - ahead)
    }
}

/// The latest value and the worst of the last five seconds.
#[derive(Debug, Default)]
pub struct Recent {
    values: VecDeque<(i64, i64)>,
    last: Option<i64>,
}

impl Recent {
    pub const SPAN_US: i64 = 5_000_000;

    pub fn add(&mut self, at: i64, value: i64) {
        // Whatever is smaller and older is never the worst again.
        while self.values.back().is_some_and(|(_, v)| *v <= value) {
            self.values.pop_back();
        }
        self.values.push_back((at, value));
        self.forget(at);
        self.last = Some(value);
    }

    fn forget(&mut self, now: i64) {
        while self
            .values
            .front()
            .is_some_and(|(at, _)| now - at > Self::SPAN_US)
        {
            self.values.pop_front();
        }
    }

    pub fn latest(&self) -> Option<i64> {
        self.last
    }

    pub fn worst(&mut self, now: i64) -> Option<i64> {
        self.forget(now);
        self.values.front().map(|(_, v)| *v)
    }
}

/// The value below which `share` of all are, by the nearest rank.
pub fn percentile(values: &mut [i64], share: f64) -> Option<i64> {
    values.sort_unstable();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let rank = (values.len() as f64 * share).ceil() as usize;
    values.get(rank.saturating_sub(1)).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_quickest_answer_sets_the_clock() {
        let mut clock = Clock::default();
        assert_eq!(clock.ours(5), None);
        // Theirs is 1,000,000 ahead. The first answer was held up by 9,000.
        clock.answered(0, 1_001_000, 11_000);
        clock.answered(20_000, 1_021_000, 22_000);
        clock.answered(30_000, 1_035_000, 36_000);
        assert_eq!(clock.round_trip(), Some(2_000));
        assert_eq!(clock.ours(1_021_000), Some(21_000));
        // It follows once the old ones are gone.
        for i in 0..32 {
            clock.answered(i, 500 + i, i + 10);
        }
        assert_eq!(clock.ours(500), Some(5));
    }

    #[test]
    fn the_worst_is_forgotten_after_five_seconds() {
        let mut r = Recent::default();
        assert_eq!((r.latest(), r.worst(0)), (None, None));
        r.add(0, 50);
        r.add(1_000_000, 90);
        r.add(2_000_000, 10);
        r.add(3_000_000, 20);
        assert_eq!((r.latest(), r.worst(3_000_000)), (Some(20), Some(90)));
        assert_eq!(r.worst(6_500_000), Some(20));
        assert_eq!(r.worst(9_000_000), None);
        assert_eq!(r.latest(), Some(20));
    }

    #[test]
    fn percentiles_are_values_that_occurred() {
        let mut v: Vec<i64> = (1..=100).rev().collect();
        assert_eq!(percentile(&mut v, 0.5), Some(50));
        assert_eq!(percentile(&mut v, 0.95), Some(95));
        assert_eq!(percentile(&mut [7], 0.95), Some(7));
        assert_eq!(percentile(&mut [], 0.5), None);
    }
}
