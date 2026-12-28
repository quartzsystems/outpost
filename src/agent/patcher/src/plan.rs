// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What is due, by the policy and the clock. No I/O here, and no clock.

use std::collections::{BTreeMap, HashMap, HashSet};

use jiff::{Timestamp, tz::TimeZone};
use patching::{Classification, Mode, Schedule, Settings, Span, State};
use serde::{Deserialize, Serialize};
use updates::{Found, Update, UpdateId};

/// Seconds in a day.
const DAY: i64 = 86_400;
/// After an assessment that failed, unless it is due sooner.
const AGAIN: i64 = 3600;

/// The clock and the calendar of this device.
#[derive(Debug, Clone)]
pub struct Now {
    /// Seconds since 1970.
    pub at: i64,
    pub zone: TimeZone,
}

impl Now {
    pub fn new(at: i64, zone: TimeZone) -> Self {
        Self { at, zone }
    }

    fn stamp(&self) -> Timestamp {
        Timestamp::from_second(self.at).unwrap_or(Timestamp::UNIX_EPOCH)
    }

    fn next(&self, schedule: &Schedule) -> Option<Span> {
        schedule.next(self.stamp(), &self.zone)
    }

    /// The span of a schedule that is open.
    pub fn open(&self, schedule: &Schedule) -> Option<Span> {
        self.next(schedule).filter(|s| s.contains(self.stamp()))
    }

    /// When a schedule's next span begins; the one that is open began.
    pub fn next_start(&self, schedule: &Schedule) -> Option<i64> {
        let mut span = self.next(schedule)?;
        if span.contains(self.stamp()) {
            span = schedule.next(span.end, &self.zone)?;
        }
        Some(span.start.as_second())
    }

    /// The end of the first whole span since `since`, if that is over.
    fn passed(&self, schedule: &Schedule, since: i64) -> Option<i64> {
        let since = Timestamp::from_second(since).ok()?;
        let mut span = schedule.next(since, &self.zone)?;
        if span.start < since {
            span = schedule.next(span.end, &self.zone)?;
        }
        (span.end <= self.stamp()).then(|| span.end.as_second())
    }
}

/// The policy this device goes by.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Applies {
    pub version: u64,
    /// `None` without an update policy.
    pub settings: Option<Settings>,
    pub excluded: HashSet<i32>,
}

impl Applies {
    pub fn automation(&self) -> Option<&Settings> {
        self.settings.as_ref().filter(|s| s.automation)
    }

    /// Whether the policy has this installed, be it now or on its schedule:
    /// what is pending or missing.
    pub fn deploys(&self, u: &Update) -> bool {
        self.settings
            .as_ref()
            .is_some_and(|s| s.mode(u.classification) == Mode::Deploy)
            && !u.kb.is_some_and(|kb| self.excluded.contains(&kb.0))
    }

    /// When the policy installs this, if it does.
    pub fn schedule(&self, u: &Update) -> Option<&Schedule> {
        self.automation()
            .filter(|_| self.deploys(u))
            .map(|s| s.installs(u.classification))
    }
}

/// An update the policy is to install.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wanted {
    /// Since when it is to be installed on this schedule.
    since: i64,
    schedule: Schedule,
    /// When a span had passed without that.
    pub missing_since: Option<i64>,
    /// When it was last tried, and last fetched.
    #[serde(default)]
    pub tried_at: i64,
    #[serde(default)]
    pub fetched_at: i64,
}

/// Keeps track of what the policy is to install, and of what it should have.
pub fn review(wanted: &mut BTreeMap<String, Wanted>, policy: &Applies, found: &[Found], now: &Now) {
    let needed: HashMap<&str, &Schedule> = found
        .iter()
        .filter(|f| f.state == State::Needed)
        .filter_map(|f| Some((f.update.id.id.as_str(), policy.schedule(&f.update)?)))
        .collect();
    wanted.retain(|id, _| needed.contains_key(id.as_str()));
    for (id, schedule) in needed {
        let w = wanted.entry(id.to_owned()).or_insert_with(|| Wanted {
            since: now.at,
            schedule: schedule.clone(),
            missing_since: None,
            tried_at: 0,
            fetched_at: 0,
        });
        // On another schedule, its spans of the past are no reproach. A clock
        // that was wrong is none either.
        if w.schedule != *schedule || w.since > now.at {
            w.schedule = schedule.clone();
            w.since = now.at;
        }
        w.tried_at = w.tried_at.min(now.at);
        w.fetched_at = w.fetched_at.min(now.at);
        if w.missing_since.is_none() {
            w.missing_since = now.passed(schedule, w.since);
        }
    }
}

fn needed<'a>(policy: &'a Applies, found: &'a [Found]) -> impl Iterator<Item = &'a Found> {
    found
        .iter()
        .filter(|f| f.state == State::Needed && policy.schedule(&f.update).is_some())
}

/// What is to be installed now: whose span is open and which was not tried
/// in it.
pub fn installs(
    policy: &Applies,
    wanted: &BTreeMap<String, Wanted>,
    found: &[Found],
    now: &Now,
) -> Vec<UpdateId> {
    needed(policy, found)
        .filter(|f| {
            let span = policy.schedule(&f.update).and_then(|s| now.open(s));
            let tried = wanted.get(&f.update.id.id).map_or(0, |w| w.tried_at);
            span.is_some_and(|s| tried < s.start.as_second())
        })
        .map(|f| f.update.id.clone())
        .collect()
}

/// What is to be fetched now.
pub fn downloads(
    policy: &Applies,
    wanted: &BTreeMap<String, Wanted>,
    found: &[Found],
    now: &Now,
) -> Vec<UpdateId> {
    let Some(span) = policy.automation().and_then(|s| now.open(&s.download)) else {
        return Vec::new();
    };
    needed(policy, found)
        .filter(|f| {
            let fetched = wanted.get(&f.update.id.id).map_or(0, |w| w.fetched_at);
            !f.downloaded && fetched < span.start.as_second()
        })
        .map(|f| f.update.id.clone())
        .collect()
}

/// Whether the device is to be restarted now, given when that was last done.
/// Once in a span: a restart that does not help is not repeated.
pub fn restart(
    policy: &Applies,
    restarted_at: i64,
    now: &Now,
    signed_in: impl Fn() -> bool,
) -> bool {
    policy.automation().is_some_and(|s| {
        now.open(&s.reboot.schedule)
            .is_some_and(|span| restarted_at.min(now.at) < span.start.as_second())
            && !(s.reboot.skip_while_signed_in && signed_in())
    })
}

/// The second of the day at which a device is assessed: each has its own.
pub fn offset(device_id: &str) -> i64 {
    // FNV-1a.
    let hash = device_id.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    i64::try_from(hash % DAY.unsigned_abs()).unwrap_or(0)
}

/// When to assess next, given when that was last tried and whether it worked.
pub fn assessment(tried_at: i64, failed: bool, offset: i64, now: i64) -> i64 {
    if tried_at == 0 {
        return now;
    }
    // Not in the future, whatever the clock said then.
    let tried_at = tried_at.min(now);
    let daily = tried_at + 1 + (offset - tried_at - 1).rem_euclid(DAY);
    if failed {
        daily.min(tried_at + AGAIN)
    } else {
        daily
    }
}

/// When the policy next does what; 0 for not at all.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Times {
    pub download: i64,
    pub install: i64,
    pub feature_install: i64,
    pub restart: i64,
}

pub fn times(policy: &Applies, now: &Now) -> Times {
    let Some(s) = policy.automation() else {
        return Times::default();
    };
    let deployed = |feature: bool| {
        s.rules
            .iter()
            .filter(move |r| {
                r.mode == Mode::Deploy
                    && (r.classification == Classification::FeatureUpdates) == feature
            })
            .filter_map(|r| now.next_start(s.installs(r.classification)))
            .min()
            .unwrap_or(0)
    };
    let (install, feature_install) = (deployed(false), deployed(true));
    let start = |schedule| now.next_start(schedule).unwrap_or(0);
    Times {
        download: if install + feature_install > 0 {
            start(&s.download)
        } else {
            0
        },
        install,
        feature_install,
        restart: start(&s.reboot.schedule),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use patching::{Kb, Repeat};

    use super::*;

    fn at(text: &str) -> Now {
        let at: Timestamp = text.parse().unwrap();
        Now::new(at.as_second(), TimeZone::UTC)
    }

    fn second(text: &str) -> i64 {
        at(text).at
    }

    /// Installs from 01:00 to 04:00, downloads from 20:00 to 23:00 and
    /// restarts from 04:00 to 05:00, each day.
    fn policy() -> Applies {
        let mut settings = Settings::new(false);
        settings.automation = true;
        Applies {
            version: 1,
            settings: Some(settings),
            excluded: HashSet::from([5_000_009]),
        }
    }

    fn found(id: &str, classification: Classification) -> Found {
        Found {
            update: Update {
                id: UpdateId {
                    id: id.into(),
                    revision: 1,
                },
                kb: (id == "excluded").then_some(Kb(5_000_009)),
                title: id.into(),
                classification,
                severity: String::new(),
                released: None,
                size: 1,
                needs_restart: false,
                support_url: String::new(),
            },
            state: State::Needed,
            downloaded: false,
        }
    }

    fn all() -> Vec<Found> {
        vec![
            found("a", Classification::SecurityUpdates),
            found("driver", Classification::Drivers),
            found("excluded", Classification::Updates),
            Found {
                state: State::Installed,
                ..found("there", Classification::Updates)
            },
        ]
    }

    fn names(ids: &[UpdateId]) -> Vec<&str> {
        ids.iter().map(|i| i.id.as_str()).collect()
    }

    #[test]
    fn only_what_is_deployed_is_installed_once_in_each_of_its_spans() {
        let (p, all) = (policy(), all());
        let mut w = BTreeMap::new();
        review(&mut w, &p, &all, &at("2026-03-05T00:00:00Z"));
        let due = |w: &_, t| names(&installs(&p, w, &all, &at(t))).join(" ");
        assert_eq!(due(&w, "2026-03-05T00:59:59Z"), "");
        assert_eq!(due(&w, "2026-03-05T01:00:00Z"), "a");
        assert_eq!(due(&w, "2026-03-05T03:59:59Z"), "a");
        assert_eq!(due(&w, "2026-03-05T04:00:00Z"), "");
        w.get_mut("a").unwrap().tried_at = second("2026-03-05T01:00:00Z");
        assert_eq!(due(&w, "2026-03-05T02:00:00Z"), "");
        assert_eq!(due(&w, "2026-03-06T02:00:00Z"), "a", "the next night");

        let fetch = |w: &_, t| names(&downloads(&p, w, &all, &at(t))).join(" ");
        assert_eq!(fetch(&w, "2026-03-05T19:00:00Z"), "");
        assert_eq!(fetch(&w, "2026-03-05T21:00:00Z"), "a");

        // One with its own schedule follows that.
        let mut own = p.clone();
        own.settings.as_mut().unwrap().rules[0].schedule = Some(Schedule {
            repeat: Repeat::Daily,
            from: "12:00".into(),
            to: "13:00".into(),
        });
        let due = |t| installs(&own, &w, &all, &at(t)).len();
        assert_eq!(
            (due("2026-03-06T02:00:00Z"), due("2026-03-06T12:30:00Z")),
            (0, 1)
        );

        // Off, nothing is due.
        let mut off = p.clone();
        off.settings.as_mut().unwrap().automation = false;
        assert!(installs(&off, &w, &all, &at("2026-03-06T02:00:00Z")).is_empty());
        assert_eq!(times(&off, &at("2026-03-06T02:00:00Z")), Times::default());
        assert!(!restart(&off, 0, &at("2026-03-06T04:30:00Z"), || false));
        assert!(off.deploys(&all[0].update), "but a person may ask for it");
    }

    #[test]
    fn an_update_is_missing_once_a_whole_span_has_passed() {
        let (mut p, all) = (policy(), all());
        let mut w = BTreeMap::new();
        let mut since = |p: &Applies, t: &str| {
            review(&mut w, p, &all, &at(t));
            assert_eq!(w.len(), 1);
            w["a"].missing_since
        };
        // Found within a span, which is not held against it.
        assert_eq!(since(&p, "2026-03-05T02:00:00Z"), None);
        assert_eq!(since(&p, "2026-03-05T05:00:00Z"), None);
        assert_eq!(since(&p, "2026-03-06T03:59:59Z"), None);
        let missing = Some(second("2026-03-06T04:00:00Z"));
        assert_eq!(since(&p, "2026-03-06T04:00:00Z"), missing);
        // The device was off for a week: still since then.
        assert_eq!(since(&p, "2026-03-13T00:00:00Z"), missing);

        // Another schedule does not look back.
        let mut w = BTreeMap::new();
        review(&mut w, &p, &all, &at("2026-03-05T05:00:00Z"));
        p.settings.as_mut().unwrap().install.from = "02:00".into();
        review(&mut w, &p, &all, &at("2026-03-06T12:00:00Z"));
        assert_eq!(w["a"].missing_since, None);
        // Excluded, it is not wanted at all.
        let mut none = p.clone();
        none.settings.as_mut().unwrap().rules[0].mode = Mode::AssessmentOnly;
        review(&mut w, &none, &all, &at("2026-03-06T12:00:00Z"));
        assert!(w.is_empty());
    }

    #[test]
    fn a_restart_is_tried_once_in_a_span_and_not_under_someones_hands() {
        let p = policy();
        let now = at("2026-03-05T04:30:00Z");
        assert!(restart(&p, 0, &now, || false));
        assert!(!restart(&p, 0, &now, || true));
        assert!(!restart(&p, second("2026-03-05T04:10:00Z"), &now, || false));
        assert!(restart(&p, second("2026-03-04T04:10:00Z"), &now, || false));
        assert!(!restart(&p, 0, &at("2026-03-05T05:00:00Z"), || false));
    }

    #[test]
    fn what_comes_next_is_told() {
        let mut p = policy();
        let of = |p: &Applies, t| times(p, &at(t));
        let t = of(&p, "2026-03-05T02:00:00Z");
        assert_eq!(t.install, second("2026-03-06T01:00:00Z"));
        assert_eq!(t.download, second("2026-03-05T20:00:00Z"));
        assert_eq!(t.restart, second("2026-03-05T04:00:00Z"));
        assert_eq!(t.feature_install, 0, "left to a person");
        let rules = &mut p.settings.as_mut().unwrap().rules;
        for r in rules.iter_mut() {
            r.mode = Mode::AssessmentOnly;
        }
        assert_eq!(of(&p, "2026-03-05T02:00:00Z").download, 0);
        p.settings.as_mut().unwrap().rules[7].mode = Mode::Deploy;
        let t = of(&p, "2026-03-05T00:00:00Z");
        assert_eq!(
            (t.install, t.feature_install),
            (0, second("2026-03-05T01:00:00Z"))
        );
    }

    #[test]
    fn assessments_are_daily_at_the_devices_own_time() {
        let offsets: HashSet<i64> = (0..100).map(|n| offset(&format!("device {n}"))).collect();
        assert!(offsets.len() > 95 && offsets.iter().all(|o| (0..DAY).contains(o)));
        let now = 100 * DAY;
        assert_eq!(assessment(0, false, 5, now), now);
        assert_eq!(assessment(now, false, 5, now), now + 5);
        assert_eq!(assessment(now + 5, false, 5, now + 5), now + DAY + 5);
        assert_eq!(assessment(now + 6, false, 5, now + 10), now + DAY + 5);
        assert_eq!(assessment(now + 6, true, 5, now + 10), now + 6 + AGAIN);
        // The clock was a year ahead.
        assert_eq!(assessment(now + 365 * DAY, false, 5, now), now + 5);
    }
}
