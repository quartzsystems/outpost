// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! How long each stage of a picture's way takes.

use std::{
    collections::VecDeque,
    io::{self, Write},
};

use session::timing::{Recent, percentile};

use crate::connection::Arrived;

/// The stages, from the change of the screen to the picture in the window.
pub const STAGES: [&str; 7] = [
    "Capture", "Encode", "Send", "Network", "Decode", "Show", "Total",
];

/// How long each stage took one picture, in microseconds; `None` where that
/// is not known, as for a picture sent again only to be sharper.
pub type Took = [Option<i64>; 7];

/// A picture's way through the viewer.
#[derive(Debug, Clone)]
pub struct Shown {
    pub number: u64,
    pub key: bool,
    pub bytes: usize,
    pub dropped: u64,
    /// By this machine's clock: changed, captured, encoded, sent, received,
    /// decoded, shown. 0: not known.
    pub at: [i64; 7],
}

impl Shown {
    pub fn new(arrived: &Arrived, decoded_us: i64, shown_us: i64) -> Self {
        let t = arrived.times.unwrap_or_default();
        Self {
            number: arrived.frame.number,
            key: arrived.frame.key,
            bytes: arrived.frame.data.len(),
            dropped: arrived.frame.times.dropped,
            at: [
                t.changed_us,
                t.captured_us,
                t.encoded_us,
                t.sent_us,
                arrived.received_us,
                decoded_us,
                shown_us,
            ],
        }
    }

    pub fn took(&self) -> Took {
        let between = |from: usize, to: usize| {
            let (from, to) = (self.at[from], self.at[to]);
            // The clocks agree to within a few hundred microseconds only.
            (from != 0 && to != 0).then(|| (to - from).max(0))
        };
        [
            between(0, 1),
            between(1, 2),
            between(2, 3),
            between(3, 4),
            between(4, 5),
            between(5, 6),
            between(0, 6),
        ]
    }
}

/// The latest of everything, for the Statistics overlay.
#[derive(Default)]
pub struct Stats {
    stages: [Recent; 7],
    input: Recent,
    /// When pictures were shown lately, and their sizes.
    shown: VecDeque<(i64, usize)>,
    pub dropped: u64,
}

impl Stats {
    pub fn add(&mut self, shown: &Shown) {
        let now = shown.at[6];
        for (stage, took) in self.stages.iter_mut().zip(shown.took()) {
            if let Some(took) = took {
                stage.add(now, took);
            }
        }
        self.shown.push_back((now, shown.bytes));
        self.dropped = shown.dropped;
        self.forget(now);
    }

    pub fn input_done(&mut self, now: i64, took: i64) {
        self.input.add(now, took);
    }

    fn forget(&mut self, now: i64) {
        while self
            .shown
            .front()
            .is_some_and(|(at, _)| now - at > 1_000_000)
        {
            self.shown.pop_front();
        }
    }

    /// Pictures and bits of the last second.
    pub fn rate(&mut self, now: i64) -> (usize, usize) {
        self.forget(now);
        let bytes: usize = self.shown.iter().map(|(_, b)| b).sum();
        (self.shown.len(), bytes * 8)
    }

    /// The latest and the worst of the last 5 seconds of each stage.
    pub fn stages(&mut self, now: i64) -> [(Option<i64>, Option<i64>); 7] {
        self.stages.each_mut().map(|s| (s.latest(), s.worst(now)))
    }

    pub fn input(&mut self, now: i64) -> (Option<i64>, Option<i64>) {
        (self.input.latest(), self.input.worst(now))
    }
}

/// Every picture of a session as a line of a CSV file, times in microseconds
/// since 1970 by this machine's clock.
pub struct Record<W: Write>(W);

impl<W: Write> Record<W> {
    pub fn new(mut to: W) -> io::Result<Self> {
        writeln!(
            to,
            "frame,key,bytes,dropped,changed_us,captured_us,encoded_us,sent_us,received_us,\
             decoded_us,shown_us"
        )?;
        Ok(Self(to))
    }

    pub fn add(&mut self, s: &Shown) -> io::Result<()> {
        let times =
            s.at.map(|t| if t == 0 { String::new() } else { t.to_string() });
        writeln!(
            self.0,
            "{},{},{},{},{}",
            s.number,
            u8::from(s.key),
            s.bytes,
            s.dropped,
            times.join(",")
        )
    }

    pub fn finish(mut self) -> io::Result<()> {
        self.0.flush()
    }
}

/// The median and the 95th percentile of each stage.
#[derive(Default)]
pub struct Summary(Vec<Took>);

impl Summary {
    pub fn add(&mut self, shown: &Shown) {
        self.0.push(shown.took());
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn stages(&self) -> [Option<(i64, i64)>; 7] {
        std::array::from_fn(|i| {
            let mut all: Vec<i64> = self.0.iter().filter_map(|t| t[i]).collect();
            Some((percentile(&mut all, 0.5)?, percentile(&mut all, 0.95)?))
        })
    }
}
