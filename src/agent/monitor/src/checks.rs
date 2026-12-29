// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The policy's checks, run on the device's own samples.
//!
//! What is open and what is not is remembered on disk, so a restart neither
//! repeats an alert nor forgets one. Time only comes in from outside.

use std::{
    collections::{HashMap, VecDeque},
    fs,
    path::PathBuf,
    time::Duration,
};

use agent::Patched;
use facts::{is_system_volume, same_volume};
use service::State as ServiceState;
use tokio::time::Instant;
use wire::{
    AlertEvent, Check, DiskCheck, LoadCheck, PASS_FOR, Policy, Sample, VolumeUse, alert_event,
    check, disk_check,
};

/// Loads are judged by their average over this long.
const WINDOW: Duration = Duration::from_secs(60);
/// A window may lack this much at its beginning.
const SLACK: Duration = Duration::from_secs(10);
/// A service must be down for this long.
const DOWN_FOR: Duration = Duration::from_secs(120);
/// After a longer gap between samples the device was asleep, and what was
/// before says nothing about now.
const GAP: Duration = Duration::from_secs(30);
/// In seconds.
const DAY: i64 = 24 * 60 * 60;

#[derive(Debug, Clone, PartialEq)]
enum Verdict {
    /// For long enough, with what to say about it.
    Fails(String),
    /// But not for long enough.
    MayFail,
    Passes,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Standing {
    /// `None` until it is known: the server may have it open from before.
    open: Option<bool>,
    passes_since: Option<Instant>,
}

/// A load above its limit.
#[derive(Debug, Clone, Copy)]
struct High {
    since: Instant,
    sum: f64,
    count: f64,
}

pub struct Checks {
    file: PathBuf,
    policy: Policy,
    /// By check and subject.
    standing: HashMap<(String, String), Standing>,
    /// CPU and memory in percent, over the last [`WINDOW`].
    loads: VecDeque<(Instant, [f64; 2])>,
    high: HashMap<String, High>,
    /// Services by check, and since when they are down.
    down: HashMap<String, Instant>,
}

impl Checks {
    pub fn load(file: PathBuf) -> Self {
        let standing = fs::read_to_string(&file)
            .map(|text| read(&text))
            .unwrap_or_default();
        Self {
            file,
            policy: Policy::default(),
            standing,
            loads: VecDeque::new(),
            high: HashMap::new(),
            down: HashMap::new(),
        }
    }

    /// Takes on another policy. The server closes the alerts of checks that
    /// are gone; here they are only forgotten.
    pub fn apply(&mut self, policy: Policy) {
        self.policy = policy;
        let checks = &self.policy.checks;
        let before = self.standing.len();
        self.standing
            .retain(|(id, _), _| checks.iter().any(|c| c.id == *id));
        self.high.retain(|id, _| checks.iter().any(|c| c.id == *id));
        self.down.retain(|id, _| checks.iter().any(|c| c.id == *id));
        if self.standing.len() != before {
            self.save();
        }
    }

    /// Remembers what is open. Call it once the events are in the queue: the
    /// other way round one could be lost.
    pub fn save(&self) {
        let mut lines: Vec<_> = self
            .standing
            .iter()
            .filter_map(|((id, subject), s)| {
                let state = if s.open? { "open" } else { "closed" };
                Some(format!("{state}\t{id}\t{subject}\n"))
            })
            .collect();
        lines.sort_unstable();
        if let Err(e) = link::write_private(&self.file, lines.concat().as_bytes()) {
            tracing::warn!(error = %e, "cannot remember which alerts are open");
        }
    }

    /// The names of the services to look at.
    pub fn services(&self) -> Vec<String> {
        let mut names: Vec<_> = self
            .policy
            .checks
            .iter()
            .filter_map(service_name)
            .map(str::to_owned)
            .collect();
        names.sort_unstable();
        names.dedup();
        names
    }

    pub fn sample(&mut self, sample: &Sample, now: Instant) -> Vec<AlertEvent> {
        if self
            .loads
            .back()
            .is_some_and(|(last, _)| now.duration_since(*last) > GAP)
        {
            self.loads.clear();
            self.high.clear();
            self.down.clear();
            for s in self.standing.values_mut() {
                s.passes_since = None;
            }
        }
        #[allow(clippy::cast_precision_loss)]
        let memory = if sample.memory_total > 0 {
            sample.memory_used as f64 * 100.0 / sample.memory_total as f64
        } else {
            0.0
        };
        self.loads.push_back((now, [sample.cpu_percent, memory]));
        while self
            .loads
            .front()
            .is_some_and(|(at, _)| now.duration_since(*at) > WINDOW)
        {
            self.loads.pop_front();
        }

        let at = sample.at_ms.div_euclid(1000);
        let mut events = Vec::new();
        for check in self.policy.checks.clone() {
            match &check.kind {
                Some(check::Kind::Cpu(limit)) => {
                    let verdict = self.load_verdict(&check.id, limit, 0, now);
                    events.extend(self.settle(&check, "", verdict, now, at));
                }
                Some(check::Kind::Memory(limit)) => {
                    let verdict = self.load_verdict(&check.id, limit, 1, now);
                    events.extend(self.settle(&check, "", verdict, now, at));
                }
                Some(check::Kind::Disk(limit)) => {
                    for (volume, verdict) in self.disk_verdicts(&check.id, limit, &sample.volumes) {
                        events.extend(self.settle(&check, &volume, Some(verdict), now, at));
                    }
                }
                Some(
                    check::Kind::Service(_)
                    | check::Kind::UpdatesMissing(_)
                    | check::Kind::RestartPending(_),
                )
                | None => {}
            }
        }
        events
    }

    /// `states` holds what [`services`](Self::services) asked for.
    pub fn service_states(
        &mut self,
        states: &HashMap<String, ServiceState>,
        now: Instant,
        at: i64,
    ) -> Vec<AlertEvent> {
        let mut events = Vec::new();
        for check in self.policy.checks.clone() {
            let Some(name) = service_name(&check) else {
                continue;
            };
            let verdict = match states.get(name) {
                None => continue,
                Some(ServiceState::Running) => {
                    self.down.remove(&check.id);
                    Verdict::Passes
                }
                Some(state) => {
                    let since = *self.down.entry(check.id.clone()).or_insert(now);
                    if now.duration_since(since) < DOWN_FOR {
                        Verdict::MayFail
                    } else if *state == ServiceState::Missing {
                        Verdict::Fails(format!("{name} does not exist"))
                    } else {
                        Verdict::Fails(format!("{name} is not running"))
                    }
                }
            };
            events.extend(self.settle(&check, "", Some(verdict), now, at));
        }
        events
    }

    /// By the device's clock: what counts are days, and restarts between.
    pub fn updates(&mut self, patched: Patched, now: Instant, at: i64) -> Vec<AlertEvent> {
        let mut events = Vec::new();
        for check in self.policy.checks.clone() {
            let (days, since) = match &check.kind {
                Some(check::Kind::UpdatesMissing(c)) => (c.days, patched.missing_since),
                Some(check::Kind::RestartPending(c)) => (c.days, patched.restart_pending_since),
                _ => continue,
            };
            let passed = (at - since) / DAY;
            // Fewer days than that is fine: the one that failed is over.
            let verdict = if since == 0 || passed < i64::from(days) {
                Verdict::Passes
            } else {
                let passed = match passed {
                    1 => "1 day".to_owned(),
                    n => format!("{n} days"),
                };
                Verdict::Fails(match (&check.kind, patched.missing) {
                    (Some(check::Kind::RestartPending(_)), _) => {
                        format!("A restart has been pending for {passed}")
                    }
                    (_, 1) => format!("An update has been missing for {passed}"),
                    (_, n) => format!("{n} updates are missing, the first for {passed}"),
                })
            };
            events.extend(self.settle(&check, "", Some(verdict), now, at));
        }
        events
    }

    /// `None` until there is a whole minute to judge by.
    fn load_verdict(
        &mut self,
        id: &str,
        limit: &LoadCheck,
        which: usize,
        now: Instant,
    ) -> Option<Verdict> {
        let first = self.loads.front()?.0;
        if now.duration_since(first) + SLACK < WINDOW {
            return None;
        }
        #[allow(clippy::cast_precision_loss)]
        let average =
            self.loads.iter().map(|(_, l)| l[which]).sum::<f64>() / self.loads.len() as f64;
        if average <= f64::from(limit.percent) {
            self.high.remove(id);
            return Some(Verdict::Passes);
        }
        let high = self.high.entry(id.to_owned()).or_insert(High {
            // The average is of the time since then.
            since: first,
            sum: 0.0,
            count: 0.0,
        });
        high.sum += average;
        high.count += 1.0;
        let needed = Duration::from_secs(60 * u64::from(limit.minutes));
        if now.duration_since(high.since) < needed {
            return Some(Verdict::MayFail);
        }
        let average = high.sum / high.count;
        let minutes = match limit.minutes {
            1 => "1 minute".to_owned(),
            n => format!("{n} minutes"),
        };
        let what = ["CPU", "Memory"][which];
        Some(Verdict::Fails(format!(
            "{what} was at {average:.0}% on average for {minutes}"
        )))
    }

    /// For each volume the check is about, and for those it was about that
    /// are no longer there.
    fn disk_verdicts(
        &self,
        id: &str,
        limit: &DiskCheck,
        volumes: &[VolumeUse],
    ) -> Vec<(String, Verdict)> {
        // Not looked at this time.
        if volumes.is_empty() {
            return Vec::new();
        }
        let concerned = |v: &&VolumeUse| match limit.volumes() {
            disk_check::Volumes::All => true,
            disk_check::Volumes::System => is_system_volume(&v.name),
            disk_check::Volumes::Named => limit.names.iter().any(|n| same_volume(n, &v.name)),
            disk_check::Volumes::Unspecified => false,
        };
        let mut verdicts: Vec<_> = volumes
            .iter()
            .filter(concerned)
            .map(|v| (v.name.clone(), disk_verdict(limit, v)))
            .collect();
        for (check, subject) in self.standing.keys() {
            if check == id && !verdicts.iter().any(|(name, _)| name == subject) {
                verdicts.push((subject.clone(), Verdict::Passes));
            }
        }
        verdicts
    }

    /// Compares a verdict with what is known; an event if that changes it.
    fn settle(
        &mut self,
        check: &Check,
        subject: &str,
        verdict: Option<Verdict>,
        now: Instant,
        at: i64,
    ) -> Option<AlertEvent> {
        let standing = self
            .standing
            .entry((check.id.clone(), subject.to_owned()))
            .or_default();
        let (kind, message) = match verdict? {
            Verdict::MayFail => {
                standing.passes_since = None;
                return None;
            }
            Verdict::Fails(message) => {
                standing.passes_since = None;
                if standing.open == Some(true) {
                    return None;
                }
                standing.open = Some(true);
                (alert_event::Kind::Opened, message)
            }
            Verdict::Passes => {
                let since = *standing.passes_since.get_or_insert(now);
                if standing.open == Some(false) || now.duration_since(since) < PASS_FOR {
                    return None;
                }
                standing.open = Some(false);
                (alert_event::Kind::Closed, String::new())
            }
        };
        Some(AlertEvent {
            kind: kind.into(),
            at,
            policy_id: self.policy.id.clone(),
            check_id: check.id.clone(),
            subject: subject.to_owned(),
            name: check.name.clone(),
            severity: check.severity,
            message,
        })
    }
}

fn read(text: &str) -> HashMap<(String, String), Standing> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.splitn(3, '\t');
            let open = match fields.next()? {
                "open" => true,
                "closed" => false,
                _ => return None,
            };
            let key = (fields.next()?.to_owned(), fields.next()?.to_owned());
            let standing = Standing {
                open: Some(open),
                passes_since: None,
            };
            Some((key, standing))
        })
        .collect()
}

/// The name of a check's service on this system.
fn service_name(check: &Check) -> Option<&str> {
    let Some(check::Kind::Service(s)) = &check.kind else {
        return None;
    };
    let name = if cfg!(windows) {
        &s.windows
    } else if cfg!(target_os = "linux") {
        &s.linux
    } else {
        return None;
    };
    (!name.is_empty()).then_some(name)
}

fn disk_verdict(limit: &DiskCheck, volume: &VolumeUse) -> Verdict {
    let free = volume.total.saturating_sub(volume.used);
    let enough = match limit.free {
        Some(disk_check::Free::Percent(percent)) => {
            u128::from(free) * 100 >= u128::from(percent) * u128::from(volume.total)
        }
        Some(disk_check::Free::Gigabytes(gigabytes)) => free >= u64::from(gigabytes) << 30,
        None => true,
    };
    if enough {
        return Verdict::Passes;
    }
    Verdict::Fails(format!(
        "{} has {} free of {}",
        volume.name,
        size(free),
        size(volume.total)
    ))
}

/// "3.1 GB", "237 GB", "1.8 TB"; of 2^30 bytes, as Windows counts.
fn size(bytes: u64) -> String {
    #[allow(clippy::cast_precision_loss)]
    let gigabytes = bytes as f64 / f64::from(1 << 30);
    let (number, unit) = if gigabytes >= 1000.0 {
        (gigabytes / 1024.0, "TB")
    } else {
        (gigabytes, "GB")
    };
    if number < 99.95 {
        format!("{number:.1} {unit}")
    } else {
        format!("{number:.0} {unit}")
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use wire::{ServiceCheck, Severity};

    use super::*;

    const GB: u64 = 1 << 30;

    fn check(id: &str, kind: check::Kind) -> Check {
        Check {
            id: id.into(),
            name: format!("the {id} check"),
            severity: Severity::Critical.into(),
            kind: Some(kind),
        }
    }

    fn cpu(percent: u32, minutes: u32) -> Check {
        check("cpu", check::Kind::Cpu(LoadCheck { percent, minutes }))
    }

    fn disk(percent: u32) -> Check {
        check(
            "disk",
            check::Kind::Disk(DiskCheck {
                free: Some(disk_check::Free::Percent(percent)),
                volumes: disk_check::Volumes::All.into(),
                names: Vec::new(),
            }),
        )
    }

    /// Checks with a clock of their own.
    struct Bench {
        checks: Checks,
        now: Instant,
        at: i64,
        dir: tempfile::TempDir,
    }

    impl Bench {
        fn new(checks: Vec<Check>) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let mut bench = Self {
                checks: Checks::load(dir.path().join("checks")),
                now: Instant::now(),
                at: 1_000_000,
                dir,
            };
            bench.policy(checks);
            bench
        }

        fn policy(&mut self, checks: Vec<Check>) {
            self.checks.apply(Policy {
                id: "policy".into(),
                checks,
                ..Policy::default()
            });
        }

        fn restart(&mut self) {
            let policy = self.checks.policy.clone();
            self.checks.save();
            self.checks = Checks::load(self.dir.path().join("checks"));
            self.checks.apply(policy);
        }

        /// Samples for this many seconds; what was noticed, and when.
        fn run(&mut self, seconds: i64, cpu: f64, free: &[(&str, u64)]) -> Vec<(i64, AlertEvent)> {
            let mut events = Vec::new();
            for _ in 0..seconds / 5 {
                self.now += Duration::from_secs(5);
                self.at += 5;
                let sample = Sample {
                    at_ms: self.at * 1000,
                    cpu_percent: cpu,
                    volumes: free
                        .iter()
                        .map(|(name, free)| VolumeUse {
                            name: (*name).into(),
                            used: (100 - free) * GB,
                            total: 100 * GB,
                        })
                        .collect(),
                    ..Sample::default()
                };
                let found = self.checks.sample(&sample, self.now);
                events.extend(found.into_iter().map(|e| (self.at, e)));
            }
            events
        }
    }

    fn kinds(events: &[(i64, AlertEvent)]) -> Vec<(bool, &str)> {
        events
            .iter()
            .map(|(_, e)| (e.kind() == alert_event::Kind::Opened, &*e.subject))
            .collect()
    }

    #[test]
    fn a_load_must_stay_high_for_all_its_minutes() {
        let mut b = Bench::new(vec![cpu(90, 15)]);
        // Fine for two minutes: said once, for the server may know otherwise.
        assert_eq!(kinds(&b.run(600, 10.0, &[])), [(false, "")]);
        // A spike of a few minutes is none of our business.
        assert!(b.run(10 * 60, 99.0, &[]).is_empty());
        assert!(b.run(120, 10.0, &[]).is_empty());

        let began = b.at;
        let events = b.run(20 * 60, 97.0, &[]);
        assert_eq!(kinds(&events), [(true, "")]);
        let after = events[0].0 - began;
        assert!((15 * 60..=17 * 60).contains(&after), "{after}");
        let event = &events[0].1;
        assert_eq!(event.message, "CPU was at 97% on average for 15 minutes");
        assert_eq!(
            (&*event.name, &*event.policy_id),
            ("the cpu check", "policy")
        );

        // Hovering about the limit neither closes it nor opens another.
        for _ in 0..10 {
            assert!(b.run(60, 50.0, &[]).is_empty());
            assert!(b.run(120, 100.0, &[]).is_empty());
        }
        let events = b.run(10 * 60, 50.0, &[]);
        assert_eq!(kinds(&events), [(false, "")]);
    }

    #[test]
    fn a_volume_opens_at_once_and_closes_after_two_minutes() {
        let mut b = Bench::new(vec![disk(5)]);
        let events = b.run(5, 0.0, &[("C:", 3), ("D:", 50)]);
        assert_eq!(kinds(&events), [(true, "C:")]);
        assert_eq!(events[0].1.message, "C: has 3.0 GB free of 100 GB");
        assert!(b.run(60, 0.0, &[("C:", 3), ("D:", 4)]).len() == 1);

        let began = b.at;
        let events = b.run(300, 0.0, &[("C:", 6), ("D:", 4)]);
        assert_eq!(kinds(&events), [(false, "C:")]);
        assert_eq!(events[0].0 - began, 125);
        // Pulled out: nothing left to complain about.
        assert_eq!(kinds(&b.run(300, 0.0, &[("C:", 6)])), [(false, "D:")]);
    }

    #[test]
    fn a_restart_repeats_nothing_and_forgets_nothing() {
        let mut b = Bench::new(vec![disk(5)]);
        assert_eq!(b.run(60, 0.0, &[("/", 3)]).len(), 1);
        b.restart();
        assert!(b.run(60, 0.0, &[("/", 3)]).is_empty());
        b.restart();
        assert_eq!(kinds(&b.run(200, 0.0, &[("/", 30)])), [(false, "/")]);
        b.restart();
        assert!(b.run(600, 0.0, &[("/", 30)]).is_empty());

        // Without the check it is forgotten, and new when it is back.
        assert_eq!(b.run(5, 0.0, &[("/", 3)]).len(), 1);
        b.policy(Vec::new());
        assert!(b.run(60, 0.0, &[("/", 3)]).is_empty());
        b.policy(vec![disk(5)]);
        assert_eq!(kinds(&b.run(5, 0.0, &[("/", 3)])), [(true, "/")]);
    }

    #[test]
    fn sleep_does_not_count() {
        let mut b = Bench::new(vec![cpu(90, 5)]);
        assert!(b.run(3 * 60, 100.0, &[]).is_empty());
        b.now += Duration::from_secs(3600);
        assert!(b.run(3 * 60, 100.0, &[]).is_empty());
        assert_eq!(b.run(3 * 60, 100.0, &[]).len(), 1);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn a_service_may_be_down_for_two_minutes() {
        let mut b = Bench::new(vec![check(
            "service",
            check::Kind::Service(ServiceCheck {
                windows: "Spooler".into(),
                linux: "Spooler".into(),
            }),
        )]);
        assert_eq!(b.checks.services(), ["Spooler"]);
        let mut look = |state, seconds: u64| {
            let mut events = Vec::new();
            for _ in 0..seconds / 30 {
                b.now += Duration::from_secs(30);
                let states = HashMap::from([("Spooler".to_owned(), state)]);
                events.extend(b.checks.service_states(&states, b.now, 0));
            }
            events
        };
        // A restart in passing.
        assert!(look(ServiceState::Stopped, 120).is_empty());
        assert!(look(ServiceState::Running, 90).is_empty());
        let events = look(ServiceState::Stopped, 180);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].message, "Spooler is not running");
        assert_eq!(look(ServiceState::Running, 180).len(), 1);
        let events = look(ServiceState::Missing, 180);
        assert_eq!(events[0].message, "Spooler does not exist");
    }

    #[test]
    fn missing_updates_and_a_pending_restart_count_in_days() {
        let days = |days| wire::DaysCheck { days };
        let mut b = Bench::new(vec![
            check("missing", check::Kind::UpdatesMissing(days(3))),
            check("restart", check::Kind::RestartPending(days(1))),
        ]);
        let start = b.at;
        // How things stand for two minutes and a half.
        let mut look = |after: i64, patched: Patched| {
            let mut events = Vec::new();
            for n in 0..30 {
                b.now += Duration::from_secs(5);
                let at = start + after * DAY + n * 5;
                events.extend(b.checks.updates(patched, b.now, at));
            }
            events
        };
        let missing = |missing, since| Patched {
            missing,
            missing_since: since,
            restart_pending_since: 0,
        };
        // Fine, which is said once.
        assert_eq!(look(0, Patched::default()).len(), 2);
        assert!(look(2, missing(1, start)).is_empty());
        let events = look(4, missing(2, start));
        assert_eq!(events.len(), 1);
        assert_eq!(
            (&*events[0].check_id, &*events[0].message),
            ("missing", "2 updates are missing, the first for 4 days")
        );
        assert!(look(5, missing(2, start)).is_empty());
        // The first was installed; the other is not missing for long.
        let events = look(5, missing(1, start + 4 * DAY));
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind(), alert_event::Kind::Closed);
        let events = look(
            7,
            Patched {
                restart_pending_since: start + 6 * DAY,
                ..Patched::default()
            },
        );
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].message, "A restart has been pending for 1 day");
    }

    #[test]
    fn sizes_read_as_people_say_them() {
        assert_eq!(size(3 * GB + GB / 10), "3.1 GB");
        assert_eq!(size(237 * GB), "237 GB");
        assert_eq!(size(1843 * GB), "1.8 TB");
        assert_eq!(size(0), "0.0 GB");
    }
}
