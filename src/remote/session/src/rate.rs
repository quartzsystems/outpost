// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! How much the device sends: what the path carries, and never more, so that a
//! picture is late by as little as it can be.
//!
//! The viewer says when it has a frame. One that took longer than the
//! quickest lately has waited somewhere. When frames wait, quality goes down
//! first and then the number of frames; when they do not, the number goes up
//! first and then quality. While too much is on its way, nothing is encoded at
//! all: the next frame is made when it can be sent, from what the screen shows
//! then.
//!
//! All displays of a session share its line, and so one rate: those that
//! change have equal parts of it.

use std::collections::VecDeque;

use wire::remote::Quality;

pub const MOST_BITS: u32 = 30_000_000;
pub const FEWEST_BITS: u32 = 500_000;
/// For one display of several, however many there are.
const FEWEST_SHARED: u32 = 100_000;
const FIRST_BITS: u32 = 10_000_000;
pub const MOST_FRAMES: u32 = 60;
/// The steps between.
const FRAMES: [u32; 4] = [60, 30, 20, 10];

/// Frames wait: act.
const LATE_US: i64 = 40_000;
/// They do not: more may be tried.
const PROMPT_US: i64 = 15_000;
/// Between two steps down, for the first to take effect.
const SETTLE_US: i64 = 300_000;
/// It has gone well for this long before a step up.
const CALM_US: i64 = 1_000_000;
/// How far back the quickest is looked for. The path may have changed since.
const BASE_US: i64 = 10_000_000;
/// Frames that may be on their way beyond what the round trip accounts for.
const SLACK_US: i64 = 50_000;

/// A display that has not asked again for so long does not wait any more.
const ASKS_US: i64 = 100_000;

/// What to encode with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub bits_per_second: u32,
    pub frames_per_second: u32,
}

/// Nothing is to go beyond this, however much the path would carry.
pub fn most(quality: Quality) -> Target {
    let (bits_per_second, frames_per_second) = match quality {
        Quality::Low => (1_500_000, 15),
        Quality::Medium => (6_000_000, 30),
        Quality::High | Quality::Automatic => (MOST_BITS, MOST_FRAMES),
    };
    Target {
        bits_per_second,
        frames_per_second,
    }
}

struct Sent {
    number: u64,
    display: u32,
    at: i64,
    bytes: usize,
}

/// When a display was last let through, and when it last asked in vain.
struct Turn {
    display: u32,
    last: i64,
    asked: Option<i64>,
}

pub struct Rate {
    most: Target,
    bits: u32,
    step: usize,
    on_the_way: VecDeque<Sent>,
    /// When frames arrived and how long they took, for the quickest.
    took: VecDeque<(i64, i64)>,
    stepped_down: i64,
    /// Since when nothing has waited.
    calm_since: i64,
    /// What was sent lately, to know whether the target is made use of.
    sent: VecDeque<(i64, u32, usize)>,
    turns: Vec<Turn>,
}

impl Default for Rate {
    fn default() -> Self {
        Self {
            most: most(Quality::Automatic),
            bits: FIRST_BITS,
            step: 0,
            on_the_way: VecDeque::new(),
            took: VecDeque::new(),
            stepped_down: i64::MIN / 2,
            calm_since: 0,
            sent: VecDeque::new(),
            turns: Vec::new(),
        }
    }
}

impl Rate {
    /// For all displays together.
    pub fn target(&self) -> Target {
        Target {
            bits_per_second: self.bits,
            frames_per_second: self.frames(self.step),
        }
    }

    fn frames(&self, step: usize) -> u32 {
        FRAMES[step].min(self.most.frames_per_second)
    }

    /// For one of them: those that changed within a second share alike.
    pub fn share(&self, display: u32, now: i64) -> Target {
        let mut busy = vec![display];
        for (at, d, _) in &self.sent {
            if now - at <= 1_000_000 && !busy.contains(d) {
                busy.push(*d);
            }
        }
        let all = self.target();
        let part = all.bits_per_second / u32::try_from(busy.len()).unwrap_or(u32::MAX);
        Target {
            bits_per_second: part.max(FEWEST_SHARED),
            ..all
        }
    }

    /// Sets what is not to be gone beyond.
    pub fn limit(&mut self, most: Target) {
        if self.bits == self.most.bits_per_second {
            // Nothing is known of what the path carries beyond.
            self.bits = self.bits.max(FIRST_BITS);
        }
        self.most = most;
        self.bits = self.bits.min(most.bits_per_second);
    }

    fn quickest(&self) -> Option<i64> {
        self.took.iter().map(|(_, t)| *t).min()
    }

    /// Whether this display is to encode a frame now. While there is not room
    /// for all, they take turns: whoever has waited longest is first.
    pub fn turn(&mut self, display: u32, now: i64) -> bool {
        let last = |turns: &[Turn], of| {
            let turn = turns.iter().find(|t| t.display == of);
            turn.map_or(i64::MIN, |t| t.last)
        };
        let mine = last(&self.turns, display);
        let may = self.may_send(now)
            && !self.turns.iter().any(|t| {
                t.display != display && t.last < mine && t.asked.is_some_and(|a| now - a < ASKS_US)
            });
        let turn = match self.turns.iter_mut().find(|t| t.display == display) {
            Some(turn) => turn,
            None => self.turns.push_mut(Turn {
                display,
                last: i64::MIN,
                asked: None,
            }),
        };
        if may {
            (turn.last, turn.asked) = (now, None);
        } else {
            turn.asked = Some(now);
        }
        may
    }

    /// Whether a frame encoded now would be sent at once.
    fn may_send(&self, now: i64) -> bool {
        let Some(oldest) = self.on_the_way.front() else {
            return true;
        };
        // Before the first answer nothing is known of the path: a few go out.
        let Some(quickest) = self.quickest() else {
            return self.on_the_way.len() < 3;
        };
        let window = quickest + SLACK_US;
        // Nor more at once than the path is thought to carry in that time:
        // some frames are far larger than others.
        let bits: usize = self.on_the_way.iter().map(|s| s.bytes * 8).sum();
        let carries = i64::from(self.bits) * window / 1_000_000;
        now - oldest.at < window && i64::try_from(bits).is_ok_and(|b| b < carries)
    }

    pub fn sent(&mut self, number: u64, display: u32, bytes: usize, now: i64) {
        self.on_the_way.push_back(Sent {
            number,
            display,
            at: now,
            bytes,
        });
        self.sent.push_back((now, display, bytes));
        while self
            .sent
            .front()
            .is_some_and(|(at, ..)| now - at > 1_000_000)
        {
            self.sent.pop_front();
        }
    }

    /// The viewer has this frame, and with it all before.
    pub fn arrived(&mut self, number: u64, now: i64) {
        let mut took = None;
        while self.on_the_way.front().is_some_and(|s| s.number <= number) {
            if let Some(s) = self.on_the_way.pop_front() {
                // The time its own bytes need on the way is no waiting.
                let own = s.bytes as i64 * 8_000_000 / i64::from(self.bits.max(1));
                took = Some((now - s.at, own.min(LATE_US)));
            }
        }
        let Some((took, own)) = took else { return };
        self.took.push_back((now, took));
        while self.took.front().is_some_and(|(at, _)| now - at > BASE_US) {
            self.took.pop_front();
        }
        let waited = took - self.quickest().unwrap_or(took) - own;
        if waited > LATE_US {
            self.down(now);
        } else if waited > PROMPT_US {
            self.calm_since = now;
        } else {
            self.up(now);
        }
    }

    /// Called when a frame is held back because of what is still on its way.
    pub fn held_back(&mut self, now: i64) {
        if let Some(oldest) = self.on_the_way.front() {
            let quickest = self.quickest().unwrap_or(LATE_US);
            if now - oldest.at > quickest + SLACK_US + LATE_US {
                self.down(now);
            }
        }
    }

    fn down(&mut self, now: i64) {
        self.calm_since = now;
        if now - self.stepped_down < SETTLE_US {
            return;
        }
        self.stepped_down = now;
        // Below this a sharp picture less often is worth more.
        let enough = 1_500_000;
        if self.bits > enough {
            self.bits = (self.bits / 10 * 7).max(enough);
        } else if let Some(step) = self.fewer() {
            self.step = step;
        } else {
            self.bits = (self.bits / 10 * 7).max(FEWEST_BITS);
        }
    }

    /// The next step with fewer frames than now.
    fn fewer(&self) -> Option<usize> {
        let now = self.frames(self.step);
        (self.step + 1..FRAMES.len()).find(|s| self.frames(*s) < now)
    }

    fn up(&mut self, now: i64) {
        if now - self.calm_since < CALM_US {
            return;
        }
        if self.step > 0 {
            self.step -= 1;
            self.calm_since = now;
        } else if self.bits < self.most.bits_per_second && self.is_used() {
            self.bits = (self.bits / 100 * 115).min(self.most.bits_per_second);
            self.calm_since = now;
        }
    }

    /// Whether what is sent comes near the target: only then does it say
    /// that the path would carry more.
    fn is_used(&self) -> bool {
        let bytes: usize = self.sent.iter().map(|(.., b)| b).sum();
        bytes as u64 * 8 > u64::from(self.bits) / 2
    }

    /// A display is not shown any more: its frames that were not sent yet
    /// never arrive.
    pub fn forget(&mut self, display: u32) {
        self.on_the_way.retain(|s| s.display != display);
        self.sent.retain(|(_, d, _)| *d != display);
        self.turns.retain(|t| t.display != display);
    }

    /// The connection is another one: nothing sent before arrives any more.
    pub fn reconnected(&mut self) {
        self.on_the_way.clear();
        self.took.clear();
        self.sent.clear();
    }
}

/// Screens are not in step with us: a little early will do.
const EARLY_US: i64 = 3_000;
/// Of our own codec, pictures may be ahead of the line by so much: by more
/// than the codec saves up, or it would go on spending what it takes for left
/// over, on a few fine pictures in place of many.
pub const AHEAD_US: i64 = 500_000;

/// When the next picture may be made, so that there are not more of them than
/// there may be, nor larger ones than the line is to carry.
#[derive(Default)]
pub struct Pace {
    due: i64,
    /// Until when the line is taken by what was sent.
    taken: i64,
}

impl Pace {
    pub fn is_due(&self, now: i64) -> bool {
        now >= self.due - EARLY_US && now >= self.taken - AHEAD_US
    }

    /// One was sent. `bytes` are 0 if its encoder keeps to the rate by itself.
    pub fn sent(&mut self, now: i64, bytes: usize, target: Target) {
        // On the average, and not from one to the next.
        let each = 1_000_000 / i64::from(target.frames_per_second.max(1));
        self.due = self.due.max(now - each) + each;
        let takes = bytes as i64 * 8_000_000 / i64::from(target.bits_per_second.max(1));
        self.taken = self.taken.max(now) + takes;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A screen that always changes, over a line of this many bits a second.
    /// How long frames took at the end, and the target then.
    fn over(line: impl Fn(i64) -> i64, delay: i64, seconds: i64) -> (i64, Target, u32) {
        let mut rate = Rate::default();
        let (mut free_at, mut number) = (0i64, 0u64);
        let mut arriving: VecDeque<(i64, u64, i64)> = VecDeque::new();
        let (mut next, mut worst, mut shown) = (0i64, 0, 0);
        let end = seconds * 1_000_000;
        for now in (0..end).step_by(1000) {
            while arriving.front().is_some_and(|(at, ..)| at + delay <= now) {
                if let Some((at, n, sent)) = arriving.pop_front() {
                    rate.arrived(n, now);
                    if at > end - 2_000_000 {
                        worst = worst.max(at - sent);
                        shown += 1;
                    }
                }
            }
            if now < next {
                continue;
            }
            if !rate.may_send(now) {
                rate.held_back(now);
                continue;
            }
            let t = rate.target();
            next = now + 1_000_000 / i64::from(t.frames_per_second);
            let bits = i64::from(t.bits_per_second / t.frames_per_second);
            free_at = free_at.max(now) + bits * 1_000_000 / line(now);
            number += 1;
            arriving.push_back((free_at + delay, number, now));
            rate.sent(number, 1, usize::try_from(bits / 8).unwrap_or(0), now);
        }
        (worst, rate.target(), shown / 2)
    }

    #[test]
    fn a_good_line_is_used_in_full() {
        let (worst, target, shown) = over(|_| 1_000_000_000, 2_000, 60);
        assert_eq!(target.bits_per_second, MOST_BITS);
        assert_eq!(target.frames_per_second, 60);
        assert!(worst < 10_000, "{worst}");
        assert!(shown > 55, "{shown}");
    }

    #[test]
    fn a_thin_line_gets_less_and_stays_prompt() {
        for (line, delay) in [
            (8_000_000, 10_000),
            (3_000_000, 30_000),
            (1_000_000, 50_000),
        ] {
            let (worst, target, shown) = over(|_| line, delay, 60);
            assert!(
                i64::from(target.bits_per_second) <= line * 13 / 10,
                "{target:?}"
            );
            assert!(worst - delay < 250_000, "{line}: {worst} {target:?}");
            assert!(shown >= 4, "{line}: {shown}");
        }
    }

    #[test]
    fn frames_larger_than_the_line_go_one_by_one() {
        let mut rate = Rate::default();
        rate.sent(1, 1, 1_000, 0);
        rate.arrived(1, 200_000);
        // 250 ms at 10 Mbit/s are 312 KB.
        rate.sent(2, 1, 300_000, 200_000);
        assert!(rate.may_send(201_000));
        rate.sent(3, 1, 300_000, 201_000);
        assert!(!rate.may_send(202_000));
        rate.arrived(2, 400_000);
        assert!(rate.may_send(401_000));
    }

    #[test]
    fn it_follows_a_line_that_changes() {
        let line = |now| {
            if (20_000_000..40_000_000).contains(&now) {
                2_000_000
            } else {
                100_000_000
            }
        };
        let (_, during, _) = over(line, 10_000, 39);
        assert!(during.bits_per_second < 4_000_000, "{during:?}");
        let (worst, after, _) = over(line, 10_000, 80);
        assert!(after.bits_per_second > 15_000_000, "{after:?}");
        assert!(worst < 60_000, "{worst}");
    }

    #[test]
    fn a_still_screen_raises_nothing() {
        let mut rate = Rate::default();
        for i in 0..1000 {
            let now = i64::from(i) * 100_000;
            rate.sent(i as u64, 1, 200, now);
            rate.arrived(i as u64, now + 5_000);
        }
        assert_eq!(rate.target().bits_per_second, FIRST_BITS);
        assert!(rate.may_send(0));
    }

    #[test]
    fn nothing_is_sent_into_a_line_that_is_stuck() {
        let mut rate = Rate::default();
        for n in 0..3 {
            assert!(rate.may_send(0));
            rate.sent(n, 1, 1000, 0);
        }
        assert!(!rate.may_send(10_000));
        rate.reconnected();
        assert!(rate.may_send(10_000));
    }

    #[test]
    fn displays_that_change_share_the_line() {
        let mut rate = Rate::default();
        assert_eq!(rate.share(1, 0).bits_per_second, FIRST_BITS);
        rate.sent(1, 1, 1000, 0);
        rate.sent(2, 2, 1000, 0);
        assert_eq!(rate.share(1, 10).bits_per_second, FIRST_BITS / 2);
        assert_eq!(rate.share(3, 10).bits_per_second, FIRST_BITS / 3);
        // The second one has stood still for a while.
        rate.sent(3, 1, 1000, 2_000_000);
        assert_eq!(rate.share(1, 2_000_000).bits_per_second, FIRST_BITS);
        // One that is gone holds up nobody.
        rate.sent(4, 2, 1000, 2_000_000);
        rate.arrived(3, 2_001_000);
        assert!(!rate.may_send(3_000_000));
        rate.forget(2);
        assert!(rate.may_send(3_000_000));
    }

    #[test]
    fn nothing_goes_beyond_the_quality() {
        for (quality, bits, frames) in [
            (Quality::Low, 1_500_000, 15),
            (Quality::Medium, 6_000_000, 30),
            (Quality::High, 30_000_000, 60),
            (Quality::Automatic, 30_000_000, 60),
        ] {
            let mut rate = Rate::default();
            rate.limit(most(quality));
            for n in 0..6000 {
                let now = i64::try_from(n).unwrap_or(0) * 20_000;
                rate.sent(n, 1, 100_000, now);
                rate.arrived(n, now + 5_000);
                let target = rate.target();
                assert!(target.bits_per_second <= bits && target.frames_per_second <= frames);
            }
            let target = rate.target();
            assert_eq!(
                (target.bits_per_second, target.frames_per_second),
                (bits, frames)
            );
        }
        // Fewer frames than the quality has are the next step down.
        let mut rate = Rate::default();
        rate.limit(most(Quality::Low));
        assert_eq!(rate.fewer().map(|s| rate.frames(s)), Some(10));
    }

    #[test]
    fn displays_take_turns_where_there_is_not_room_for_all() {
        let mut rate = Rate::default();
        let mut let_through = [0; 3];
        let mut number = 0;
        // One at a time is on its way, for 20 ms; the first always asks first.
        for now in (0..3_000_000).step_by(20_000) {
            rate.arrived(number, now);
            for display in 0..3u32 {
                // Large enough that there is no room beside it.
                while rate.turn(display, now) {
                    let_through[display as usize] += 1;
                    number += 1;
                    rate.sent(number, display, 1 << 20, now);
                }
            }
        }
        let (least, most) = (let_through.iter().min(), let_through.iter().max());
        assert!(most.unwrap() - least.unwrap() <= 3, "{let_through:?}");
        // One that has nothing to show holds nobody up for long.
        let mut rate = Rate::default();
        assert!(rate.turn(1, 0) && rate.turn(2, 1));
        rate.sent(1, 1, 1 << 20, 0);
        rate.sent(2, 2, 1 << 20, 1);
        rate.sent(3, 2, 1 << 20, 2);
        assert!(!rate.turn(1, 10));
        rate.arrived(3, 20);
        assert!(!rate.turn(2, 30));
        assert!(rate.turn(2, 20 + ASKS_US));
    }

    /// How many pictures of this size go out in ten seconds of a screen that
    /// changes this often.
    fn in_ten_seconds(every_us: i64, bytes: usize, target: Target) -> i64 {
        let (mut pace, mut sent) = (Pace::default(), 0);
        let mut now = 1_000_000;
        while now < 11_000_000 {
            if pace.is_due(now) {
                pace.sent(now, bytes, target);
                sent += 1;
            }
            now += every_us;
        }
        sent
    }

    #[test]
    fn there_are_no_more_pictures_than_there_may_be() {
        for (quality, frames) in [
            (Quality::Low, 150),
            (Quality::Medium, 300),
            (Quality::High, 600),
        ] {
            // Screens of 60 Hz, a little more, and 144.
            for every in [16_667, 15_600, 6_944] {
                let sent = in_ten_seconds(every, 0, most(quality));
                assert!((frames - 4..=frames + 2).contains(&sent), "{sent}");
            }
        }
    }

    #[test]
    fn large_pictures_are_fewer() {
        for quality in [Quality::Low, Quality::Medium] {
            let most = most(quality);
            let bits = in_ten_seconds(16_667, 54_000, most) * 54_000 * 8;
            let may = i64::from(most.bits_per_second) * 10;
            // And what may be ahead.
            assert!((may * 95 / 100..may * 109 / 100).contains(&bits), "{bits}");
        }
    }
}
