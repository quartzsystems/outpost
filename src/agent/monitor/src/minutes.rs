// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What is kept of a minute's samples.

use wire::{Minute, Sample, VolumeUse};

#[derive(Default, Clone, Copy)]
struct Mean {
    sum: f64,
    count: f64,
}

impl Mean {
    fn add(&mut self, value: f64) {
        self.sum += value;
        self.count += 1.0;
    }

    fn get(self) -> f64 {
        if self.count > 0.0 {
            self.sum / self.count
        } else {
            0.0
        }
    }
}

/// The samples of one minute of the clock, summed up.
#[derive(Default)]
struct Sums {
    minute: i64,
    cpu: Mean,
    cpu_max: f64,
    memory: Mean,
    memory_max: f64,
    memory_total: u64,
    swap: Mean,
    swap_total: u64,
    sent: Mean,
    received: Mean,
    volumes: Vec<(String, Mean, u64)>,
}

impl Sums {
    #[allow(clippy::cast_precision_loss)]
    fn add(&mut self, s: &Sample) {
        self.cpu.add(s.cpu_percent);
        self.cpu_max = self.cpu_max.max(s.cpu_percent);
        self.memory.add(s.memory_used as f64);
        self.memory_max = self.memory_max.max(s.memory_used as f64);
        self.memory_total = s.memory_total;
        self.swap.add(s.swap_used as f64);
        self.swap_total = s.swap_total;
        self.sent.add(s.sent);
        self.received.add(s.received);
        for v in &s.volumes {
            let known = self.volumes.iter().position(|(name, ..)| *name == v.name);
            let index = known.unwrap_or_else(|| {
                self.volumes.push((v.name.clone(), Mean::default(), 0));
                self.volumes.len() - 1
            });
            let (_, used, total) = &mut self.volumes[index];
            used.add(v.used as f64);
            *total = v.total;
        }
    }

    fn finish(self) -> Minute {
        Minute {
            at: self.minute * 60,
            cpu_percent: self.cpu.get(),
            cpu_percent_max: self.cpu_max,
            memory_used: self.memory.get(),
            memory_used_max: self.memory_max,
            memory_total: self.memory_total,
            swap_used: self.swap.get(),
            swap_total: self.swap_total,
            sent: self.sent.get(),
            received: self.received.get(),
            volumes: self
                .volumes
                .into_iter()
                .map(|(name, used, total)| VolumeUse {
                    name,
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    used: used.get() as u64,
                    total,
                })
                .collect(),
        }
    }
}

#[derive(Default)]
pub struct Minutes(Option<Sums>);

impl Minutes {
    /// Adds a sample. Returns the minute before if this one begins another.
    pub fn add(&mut self, sample: &Sample) -> Option<Minute> {
        let minute = sample.at_ms.div_euclid(60_000);
        let done = self.0.take_if(|sums| sums.minute != minute);
        self.0
            .get_or_insert_with(|| Sums {
                minute,
                ..Sums::default()
            })
            .add(sample);
        done.map(Sums::finish)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn sample(seconds: i64, cpu: f64, used: u64) -> Sample {
        Sample {
            at_ms: seconds * 1000,
            cpu_percent: cpu,
            memory_used: used,
            memory_total: 100,
            volumes: vec![VolumeUse {
                name: "/".into(),
                used,
                total: 100,
            }],
            ..Sample::default()
        }
    }

    #[test]
    fn a_minute_is_averaged_when_the_next_begins() {
        let mut minutes = Minutes::default();
        for (at, cpu, used) in [(120, 10.0, 10), (150, 20.0, 20), (179, 60.0, 30)] {
            assert_eq!(minutes.add(&sample(at, cpu, used)), None);
        }
        let done = minutes.add(&sample(181, 99.0, 99)).unwrap();
        assert_eq!(done.at, 120);
        assert_eq!((done.cpu_percent, done.cpu_percent_max), (30.0, 60.0));
        assert_eq!((done.memory_used, done.memory_used_max), (20.0, 30.0));
        assert_eq!(done.volumes[0].used, 20);

        // Nothing for minutes the device slept through.
        assert_eq!(minutes.add(&sample(600, 1.0, 1)).unwrap().at, 180);
        assert_eq!(minutes.add(&sample(660, 1.0, 1)).unwrap().at, 600);
    }
}
