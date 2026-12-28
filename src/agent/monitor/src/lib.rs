// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! How `outpost-agent` watches over a device.
//!
//! It measures every few seconds. Of each minute one row goes to the server,
//! by way of the queue on disk; the samples themselves only while somebody
//! is looking.

mod minutes;

use std::{collections::VecDeque, time::Duration};

use agent::{Monitor, Monitoring, News};
use facts::Meter;
use tokio::{
    task::spawn_blocking,
    time::{Instant, Interval, MissedTickBehavior, interval, interval_at},
};
use wire::{LiveSamples, SAMPLE_EVERY, Sample, record::Body};

use crate::minutes::Minutes;

/// Two minutes of samples, for whoever begins to look.
const RECENT: usize = 24;

pub fn monitor(with: Monitoring) -> Monitor {
    Box::pin(async move {
        let Some(meter) = Meter::new() else {
            tracing::error!("this system cannot be measured");
            return;
        };
        Watch {
            meter: Some(Box::new(meter)),
            minutes: Minutes::default(),
            recent: VecDeque::new(),
            live: Live::Off,
            with,
        }
        .run()
        .await;
    })
}

/// Who is looking, and how closely.
enum Live {
    Off,
    /// Each sample as it is taken.
    On,
    /// More often than that. Rates are over the time since the last sample,
    /// so these have their own meter.
    Fast {
        meter: Option<Box<Meter>>,
        every: Duration,
        tick: Interval,
    },
}

struct Watch {
    with: Monitoring,
    /// `None` while it is measuring.
    meter: Option<Box<Meter>>,
    minutes: Minutes,
    recent: VecDeque<Sample>,
    live: Live,
}

/// Measures without holding up anything else: a volume may take its time.
async fn measure(slot: &mut Option<Box<Meter>>, volumes: bool) -> Option<Sample> {
    let mut meter = slot.take().or_else(|| Meter::new().map(Box::new))?;
    let (meter, sample) = spawn_blocking(move || {
        let sample = meter.sample(volumes);
        (meter, sample)
    })
    .await
    .ok()?;
    *slot = Some(meter);
    sample
}

impl Watch {
    async fn run(mut self) {
        let mut tick = interval(SAMPLE_EVERY);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = tick.tick() => self.sample().await,
                () = self.live.due() => self.live_sample().await,
                news = self.with.news.recv() => match news {
                    Some(news) => self.heard(news),
                    None => return,
                },
            }
        }
    }

    fn heard(&mut self, news: News) {
        match news {
            News::Stream(seconds) => self.stream(seconds),
            News::Disconnected => self.live = Live::Off,
            News::Connected | News::InventoryWanted => {}
        }
    }

    async fn sample(&mut self) {
        let Some(sample) = measure(&mut self.meter, true).await else {
            return;
        };
        if let Some(minute) = self.minutes.add(&sample) {
            self.with.queues.push(Body::Minute(minute));
        }
        if !matches!(self.live, Live::Off) {
            self.show(vec![sample.clone()]);
        }
        if self.recent.len() >= RECENT {
            self.recent.pop_front();
        }
        self.recent.push_back(sample);
    }

    fn show(&self, samples: Vec<Sample>) {
        self.with.outbox.push(LiveSamples { samples });
    }

    /// Begins, changes or ends what is shown live.
    fn stream(&mut self, seconds: u32) {
        let every = Duration::from_secs(seconds.into());
        if every.is_zero() {
            self.live = Live::Off;
            return;
        }
        // Also when it is on already: somebody else may have come.
        self.show(self.recent.iter().cloned().collect());
        if every >= SAMPLE_EVERY {
            self.live = Live::On;
        } else if !matches!(&self.live, Live::Fast { every: e, .. } if *e == every) {
            let mut tick = interval_at(Instant::now(), every);
            tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
            self.live = Live::Fast {
                meter: None,
                every,
                tick,
            };
        }
    }

    async fn live_sample(&mut self) {
        let Live::Fast { meter, .. } = &mut self.live else {
            return;
        };
        if let Some(sample) = measure(meter, false).await {
            self.show(vec![sample]);
        }
    }
}

impl Live {
    async fn due(&mut self) {
        match self {
            Self::Fast { tick, .. } => {
                tick.tick().await;
            }
            _ => std::future::pending().await,
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use link::{Outbox, Queues};
    use tokio::sync::{mpsc, watch};

    use super::*;

    #[tokio::test]
    async fn live_samples_begin_with_the_recent_ones_and_end() {
        let dir = tempfile::tempdir().unwrap();
        let outbox = Outbox::default();
        let (tell, news) = mpsc::unbounded_channel();
        let (_policy, policy) = watch::channel(None);
        let mut watch = Watch {
            meter: Meter::new().map(Box::new),
            minutes: Minutes::default(),
            recent: VecDeque::new(),
            live: Live::Off,
            with: Monitoring {
                outbox: outbox.clone(),
                queues: Queues::open(dir.path()),
                state: dir.path().to_owned(),
                policy,
                news,
            },
        };
        for _ in 0..3 {
            watch.sample().await;
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        // The first one has no rates yet. Nobody is looking.
        assert_eq!(watch.recent.len(), 2);
        assert!(outbox.is_empty());

        watch.stream(5);
        watch.sample().await;
        assert_eq!(outbox.len(), 2);
        watch.stream(1);
        assert!(matches!(watch.live, Live::Fast { .. }));
        watch.live_sample().await;
        tokio::time::sleep(Duration::from_millis(250)).await;
        watch.live_sample().await;
        assert_eq!(outbox.len(), 4);
        watch.heard(News::Disconnected);
        assert!(matches!(watch.live, Live::Off));
        drop(tell);
    }
}
