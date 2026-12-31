// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! How `outpost-agent` watches over a device.
//!
//! It measures every few seconds. Of each minute one row goes to the server,
//! by way of the queue on disk; the samples themselves only while somebody
//! is looking. It runs the policy's checks on them, connected or not. What the
//! device is made of it reports when that changes, and so which virtual
//! machines it has.

mod checks;
mod guests;
mod inventory;
mod minutes;

use std::{
    collections::{HashMap, VecDeque},
    time::Duration,
};

use agent::{Monitor, Monitoring, News, Patched};
use facts::Meter;
use tokio::{
    sync::mpsc,
    task::spawn_blocking,
    time::{Instant, Interval, MissedTickBehavior, interval, interval_at},
};
use wire::{AlertEvent, LiveSamples, SAMPLE_EVERY, Sample, alert_event, record::Body};

use crate::{
    checks::Checks,
    guests::Guests,
    inventory::{Inventory, LOOK_EVERY},
    minutes::Minutes,
};

/// How often the policy's services are looked at.
const SERVICES_EVERY: Duration = Duration::from_secs(30);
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
            inventory: None,
            guests: Guests::default(),
            checks: Checks::load(with.state.join("checks.state")),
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
    inventory: Option<Inventory>,
    guests: Guests,
    checks: Checks,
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

/// This device's clock, in seconds since 1970.
fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .unwrap_or(0)
}

/// Asks the service manager, which may take its time.
fn look_at_services(names: Vec<String>, to: &mpsc::Sender<HashMap<String, service::State>>) {
    if names.is_empty() {
        return;
    }
    if let Ok(to) = to.clone().try_reserve_owned() {
        spawn_blocking(move || match service::states(&names) {
            Ok(states) => {
                to.send(names.into_iter().zip(states).collect());
            }
            Err(e) => tracing::warn!(error = %e, "cannot look at services"),
        });
    }
}

/// Looks at everything beside the sampling, for it takes a while.
fn take_inventory(to: &mpsc::Sender<Inventory>) {
    // One at a time: whoever is at it will report soon.
    if let Ok(to) = to.clone().try_reserve_owned() {
        spawn_blocking(move || {
            let (hardware, software) = facts::inventory();
            to.send(Inventory::new(hardware, software));
        });
    }
}

impl Watch {
    async fn run(mut self) {
        let mut tick = interval(SAMPLE_EVERY);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut look = interval_at(Instant::now() + LOOK_EVERY, LOOK_EVERY);
        let (taken, mut inventories) = mpsc::channel(1);
        let mut services = interval(SERVICES_EVERY);
        services.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let (found, mut states) = mpsc::channel(1);
        let mut guests = interval(guests::LOOK_EVERY);
        guests.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let (listed, mut lists) = mpsc::channel(1);
        self.apply_policy();
        loop {
            tokio::select! {
                _ = tick.tick() => self.sample().await,
                () = self.live.due() => self.live_sample().await,
                Ok(()) = self.with.policy.changed() => self.apply_policy(),
                _ = services.tick() => look_at_services(self.checks.services(), &found),
                Some(states) = states.recv() => {
                    let events = self.checks.service_states(&states, Instant::now(), now());
                    self.noticed(events);
                }
                _ = look.tick() => {
                    take_inventory(&taken);
                    self.guests.look(true, &listed);
                }
                Some(inventory) = inventories.recv() => self.report(inventory),
                _ = guests.tick() => self.guests.look(false, &listed),
                Some(found) = lists.recv() => self.guests.found(found, &self.with.outbox),
                news = self.with.news.recv() => match news {
                    Some(News::Connected) => {
                        match &self.inventory {
                            Some(i) if i.is_fresh() => self.with.outbox.push(i.hash()),
                            _ => take_inventory(&taken),
                        }
                        self.guests.connected(&self.with.outbox);
                    }
                    Some(news) => self.heard(news),
                    None => return,
                },
            }
        }
    }

    fn heard(&mut self, news: News) {
        match news {
            News::Stream(seconds) => self.stream(seconds),
            News::Disconnected => {
                self.live = Live::Off;
                self.guests.disconnected();
            }
            News::InventoryWanted => {
                for part in self.inventory.iter().flat_map(Inventory::parts) {
                    self.with.outbox.push(part.clone());
                }
            }
            News::Connected => {}
        }
    }

    fn apply_policy(&mut self) {
        let policy = self.with.policy.borrow_and_update().clone();
        self.checks.apply(policy.unwrap_or_default());
    }

    fn noticed(&self, events: Vec<AlertEvent>) {
        if events.is_empty() {
            return;
        }
        for event in events {
            tracing::info!(
                check = event.name,
                subject = event.subject,
                message = event.message,
                "a check {}",
                match event.kind() {
                    alert_event::Kind::Opened => "fails",
                    _ => "passes",
                }
            );
            self.with.queues.push(Body::Alert(event));
        }
        self.checks.save();
    }

    fn report(&mut self, inventory: Inventory) {
        self.with.outbox.push(inventory.hash());
        self.inventory = Some(inventory);
    }

    async fn sample(&mut self) {
        let Some(sample) = measure(&mut self.meter, true).await else {
            return;
        };
        if let Some(minute) = self.minutes.add(&sample) {
            self.with.queues.push(Body::Minute(minute));
        }
        let mut events = self.checks.sample(&sample, Instant::now());
        let patched: Option<Patched> = *self.with.patched.borrow();
        if let Some(patched) = patched {
            events.extend(self.checks.updates(patched, Instant::now(), now()));
        }
        self.noticed(events);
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
    use tokio::sync::watch;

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
            inventory: None,
            guests: Guests::default(),
            checks: Checks::load(dir.path().join("checks")),
            with: Monitoring {
                outbox: outbox.clone(),
                queues: Queues::open(dir.path()),
                state: dir.path().to_owned(),
                policy,
                patched: watch::channel(None).1,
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
