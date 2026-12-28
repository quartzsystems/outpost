// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A simulated device: what outpost-agent keeps and sends, with values that
//! follow from the device and the minute, so the stored ones can be checked.

use std::{collections::VecDeque, time::Duration};

use sim::{Connection, Error, now_ms};
use tokio::time::{Instant, interval, sleep_until};
use wire::{
    HEARTBEAT_EVERY, Heartbeat, LiveSamples, Minute, PolicyApplied, Queue, Record, Records,
    SAMPLE_EVERY, SILENCE_LIMIT, Sample, VolumeUse, record, server_message::Body,
};

const GB: u64 = 1 << 30;
pub const MEMORY: u64 = 16 * GB;
pub const SWAP: u64 = 4 * GB;
pub const VOLUMES: [(&str, u64); 2] = [("/", 200 * GB), ("/srv", 900 * GB)];

/// As the agent does: this many records in one message, the next up to three
/// seconds after the answer, a backlog up to 15 seconds after connecting, and
/// a new minute within ten.
const MOST: usize = 60;
const BETWEEN: Duration = Duration::from_secs(2);
const BACKLOG_WITHIN: u32 = 15;
const NEW_WITHIN: u32 = 10;
const ANSWER_LIMIT: Duration = Duration::from_secs(60);

/// What device `n` measured in minute `minute`: CPU, memory and swap used,
/// bytes sent and received. Each its own for the device and the minute.
pub fn values(n: u32, minute: i64) -> [f64; 5] {
    let k = f64::from(n) + f64::from(u32::try_from(minute.rem_euclid(1000)).unwrap_or(0)) / 1000.0;
    [k / 100.0, k * 1e6, k * 1e5, k * 10.0, k * 100.0]
}

/// How much of volume `i` is used.
pub fn volume_used(n: u32, i: usize) -> u64 {
    u64::from(n) * GB / 100 + [GB, 2 * GB][i % 2]
}

fn volumes(n: u32) -> Vec<VolumeUse> {
    VOLUMES
        .iter()
        .enumerate()
        .map(|(i, (name, total))| VolumeUse {
            name: (*name).to_owned(),
            used: volume_used(n, i),
            total: *total,
        })
        .collect()
}

/// The device's queue of minutes.
pub struct Recorder {
    pub n: u32,
    /// The first minute it measured, since 1970, and the one it is in.
    first: i64,
    current: i64,
    waiting: VecDeque<Record>,
    /// Sent once more after a reconnect, as after a lost acknowledgement.
    last: Option<Record>,
    sequence: u64,
    stopped: bool,
}

impl Recorder {
    pub fn new(n: u32) -> Self {
        let minute = now_ms() / 60_000;
        Self {
            n,
            first: minute,
            current: minute,
            waiting: VecDeque::new(),
            last: None,
            sequence: 0,
            stopped: false,
        }
    }

    /// Adds the minutes that are over.
    pub fn record(&mut self) {
        let now = now_ms() / 60_000;
        while !self.stopped && self.current < now {
            let [cpu, memory, swap, sent, received] = values(self.n, self.current);
            self.sequence += 1;
            self.waiting.push_back(Record {
                sequence: self.sequence,
                body: Some(record::Body::Minute(Minute {
                    at: self.current * 60,
                    cpu_percent: cpu,
                    cpu_percent_max: cpu + 1.0,
                    memory_used: memory,
                    memory_used_max: memory + 1.0,
                    memory_total: MEMORY,
                    swap_used: swap,
                    swap_total: SWAP,
                    sent,
                    received,
                    volumes: volumes(self.n),
                })),
            });
            self.current += 1;
        }
    }

    /// Measures nothing more.
    pub fn stop(&mut self) {
        self.record();
        self.stopped = true;
    }

    /// The minutes measured, since 1970.
    pub fn minutes(&self) -> std::ops::Range<i64> {
        self.first..self.current
    }

    pub fn waiting(&self) -> usize {
        self.waiting.len()
    }

    fn reconnected(&mut self) {
        if let Some(last) = self.last.take() {
            self.waiting.push_front(last);
        }
    }

    fn records(&self) -> Records {
        Records {
            queue: Queue::Minutes.into(),
            queue_id: u64::from(self.n) + 1,
            records: self.waiting.iter().take(MOST).cloned().collect(),
        }
    }

    fn acknowledged(&mut self, sequence: u64) {
        while self.waiting.front().is_some_and(|r| r.sequence <= sequence) {
            self.last = self.waiting.pop_front();
        }
    }

    fn sample(&self, at_ms: i64) -> Sample {
        let [cpu, memory, swap, sent, received] = values(self.n, at_ms / 60_000);
        Sample {
            at_ms,
            cpu_percent: cpu,
            memory_used: memory as u64,
            memory_total: MEMORY,
            swap_used: swap as u64,
            swap_total: SWAP,
            sent,
            received,
            volumes: volumes(self.n),
        }
    }
}

/// When a connection ends.
#[derive(Clone, Copy)]
pub enum Until {
    Time(Instant),
    /// When all it measured has been acknowledged, or then.
    Delivered(Instant),
}

/// Does what an agent does on a connection. An error if the server ends it.
pub async fn stay(c: &mut Connection, device: &mut Recorder, until: Until) -> Result<(), Error> {
    let applied = PolicyApplied {
        version: c.policy.version,
        remote_access: c.policy.remote_access,
    };
    c.send(applied).await?;
    device.record();
    // Different for each device, the same every time.
    let n = device.n;
    let spread = |within: u32| Duration::from_millis(u64::from(n * 7919 % (within * 1000)));
    let phase = spread(NEW_WITHIN);
    let backlog = !device.waiting.is_empty();
    device.reconnected();
    let mut send_at = Instant::now()
        + if backlog {
            spread(BACKLOG_WITHIN)
        } else {
            phase
        };
    let mut heartbeat = interval(HEARTBEAT_EVERY);
    let mut second = interval(Duration::from_secs(1));
    let mut heard = Instant::now();
    let mut streaming: Option<tokio::time::Interval> = None;
    let end = match until {
        Until::Time(t) | Until::Delivered(t) => t,
    };
    loop {
        tokio::select! {
            body = c.next() => {
                heard = Instant::now();
                match body? {
                    Body::Acknowledge(a) => {
                        device.acknowledged(a.sequence);
                        send_at = heard + BETWEEN;
                    }
                    Body::Stream(s) => {
                        streaming = (s.interval_seconds > 0).then(|| {
                            interval(Duration::from_secs(s.interval_seconds.into()))
                        });
                        if streaming.is_some() {
                            let step = i64::try_from(SAMPLE_EVERY.as_millis()).unwrap_or(5000);
                            let now = now_ms();
                            let samples = (1..24).rev().map(|i| device.sample(now - i * step));
                            c.send(LiveSamples { samples: samples.collect() }).await?;
                        }
                    }
                    _ => {}
                }
            }
            _ = heartbeat.tick() => c.send(Heartbeat {}).await?,
            _ = async {
                match &mut streaming {
                    Some(every) => every.tick().await,
                    None => std::future::pending().await,
                }
            } => c.send(LiveSamples { samples: vec![device.sample(now_ms())] }).await?,
            _ = second.tick() => {
                let empty = device.waiting.is_empty();
                device.record();
                let now = Instant::now();
                if empty && !device.waiting.is_empty() {
                    send_at = send_at.max(now + phase);
                }
                if !device.waiting.is_empty() && now >= send_at {
                    c.send(device.records()).await?;
                    send_at = now + ANSWER_LIMIT;
                }
                if matches!(until, Until::Delivered(_)) && device.waiting.is_empty() {
                    return Ok(());
                }
            }
            () = sleep_until(heard + SILENCE_LIMIT) => {
                return Err(Error::Other("the server fell silent".into()));
            }
            () = sleep_until(end) => return Ok(()),
        }
    }
}
