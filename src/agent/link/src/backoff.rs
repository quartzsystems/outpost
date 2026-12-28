// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! How long to wait before connecting again.

use std::time::Duration;

const FIRST: Duration = Duration::from_secs(1);
const LONGEST: Duration = Duration::from_secs(5 * 60);
/// For a device the server no longer wants.
const REVOKED: Duration = Duration::from_secs(60 * 60);
/// A connection that lasted this long was a good one.
const GOOD: Duration = Duration::from_secs(60);

/// A random share of `of`, so that many agents never act at once.
pub fn share_of(of: Duration) -> Duration {
    let mut bytes = [0u8; 4];
    // Without randomness the whole is still a correct, if lonely, answer.
    if getrandom::fill(&mut bytes).is_err() {
        return of;
    }
    of.mul_f64(f64::from(u32::from_le_bytes(bytes)) / f64::from(u32::MAX))
}

/// Exponential, with full jitter.
#[derive(Debug, Default)]
pub struct Backoff {
    failures: u32,
}

impl Backoff {
    /// The most the next wait may be.
    fn limit(&self) -> Duration {
        FIRST
            .saturating_mul(2u32.saturating_pow(self.failures))
            .min(LONGEST)
    }

    /// The wait after a connection that lasted for `lasted` (zero if there was
    /// none).
    pub fn next(&mut self, lasted: Duration, revoked: bool) -> Duration {
        if revoked {
            // Within the hour, not all on the hour.
            return REVOKED - share_of(REVOKED / 10);
        }
        if lasted >= GOOD {
            self.failures = 0;
        }
        let wait = share_of(self.limit());
        self.failures = self.failures.saturating_add(1);
        wait
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_double_up_to_five_minutes_and_start_over_after_a_good_connection() {
        let mut b = Backoff::default();
        let mut limits = Vec::new();
        for _ in 0..11 {
            let limit = b.limit();
            assert!(b.next(Duration::ZERO, false) <= limit);
            limits.push(limit.as_secs());
        }
        assert_eq!(limits, [1, 2, 4, 8, 16, 32, 64, 128, 256, 300, 300]);
        b.next(Duration::from_secs(59), false);
        assert_eq!(b.limit(), LONGEST);
        assert!(b.next(GOOD, false) <= FIRST);
        for _ in 0..100 {
            b.next(Duration::ZERO, false);
        }
        assert_eq!(b.limit(), LONGEST);
    }

    #[test]
    fn waits_are_spread_out() {
        let waits: Vec<_> = (0..200).map(|_| share_of(LONGEST)).collect();
        assert!(waits.iter().any(|w| *w < LONGEST / 4));
        assert!(waits.iter().any(|w| *w > LONGEST / 4 * 3));
    }

    #[test]
    fn a_revoked_device_asks_about_once_an_hour() {
        let wait = Backoff::default().next(Duration::from_secs(600), true);
        assert!((54 * 60..=60 * 60).contains(&wait.as_secs()));
    }
}
