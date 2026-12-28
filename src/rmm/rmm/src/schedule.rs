// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! When a scheduled task is due.

use http::{ApiError, ApiResult};
use jiff::{
    Timestamp, ToSpan,
    civil::{Date, DateTime, Time, Weekday},
    tz::TimeZone,
};
use model::OffsetDateTime;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum IntervalUnit {
    Minutes,
    Hours,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DayOfWeek {
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
    Sunday,
}

impl DayOfWeek {
    const fn weekday(self) -> Weekday {
        match self {
            Self::Monday => Weekday::Monday,
            Self::Tuesday => Weekday::Tuesday,
            Self::Wednesday => Weekday::Wednesday,
            Self::Thursday => Weekday::Thursday,
            Self::Friday => Weekday::Friday,
            Self::Saturday => Weekday::Saturday,
            Self::Sunday => Weekday::Sunday,
        }
    }
}

/// When a task runs, in local time of the time zone beside it. A time that
/// is skipped when the clocks go forward counts as that much later; of one
/// that comes twice when they go back, the first counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Schedule {
    Once {
        /// Such as `2026-03-01T02:00`.
        at: String,
    },
    /// Counted from when it was saved.
    Every {
        /// At least 5 minutes, at most 365 days.
        every: u32,
        unit: IntervalUnit,
    },
    Daily {
        /// Such as `02:00`.
        time: String,
    },
    Weekly {
        days: Vec<DayOfWeek>,
        time: String,
    },
    Monthly {
        /// 1 to 31. In a shorter month, its last day.
        day: i8,
        time: String,
    },
}

const MINUTE: i64 = 60;
const YEAR: i64 = 365 * 24 * 60 * MINUTE;

fn time_of(text: &str) -> Option<Time> {
    (text.len() == 5).then(|| text.parse().ok()).flatten()
}

fn moment(at: DateTime, zone: &TimeZone) -> Option<Timestamp> {
    Some(at.to_zoned_datetime(zone.clone()).ok()?.timestamp())
}

impl Schedule {
    fn seconds(every: u32, unit: IntervalUnit) -> i64 {
        i64::from(every)
            * match unit {
                IntervalUnit::Minutes => MINUTE,
                IntervalUnit::Hours => 60 * MINUTE,
            }
    }

    pub fn validate(&self) -> ApiResult<()> {
        let time = |t: &str| {
            time_of(t)
                .map(|_| ())
                .ok_or_else(|| ApiError::validation("time: must be like 02:00"))
        };
        match self {
            Self::Once { at } => {
                if at.len() != 16 || at.parse::<DateTime>().is_err() {
                    return Err(ApiError::validation("at: must be like 2026-03-01T02:00"));
                }
            }
            Self::Every { every, unit } => {
                if !(5 * MINUTE..=YEAR).contains(&Self::seconds(*every, *unit)) {
                    return Err(ApiError::validation("every: must be 5 minutes to 365 days"));
                }
            }
            Self::Daily { time: t } => time(t)?,
            Self::Weekly { days, time: t } => {
                time(t)?;
                if days.is_empty() || days.len() > 7 {
                    return Err(ApiError::validation("days: choose at least one"));
                }
            }
            Self::Monthly { day, time: t } => {
                time(t)?;
                if !(1..=31).contains(day) {
                    return Err(ApiError::validation("day: must be 1 to 31"));
                }
            }
        }
        Ok(())
    }

    /// The first time after `now`; `None` if there is none any more. `last`
    /// is a time it was due, which an interval goes on from.
    pub fn next(
        &self,
        now: OffsetDateTime,
        last: Option<OffsetDateTime>,
        zone: &TimeZone,
    ) -> Option<OffsetDateTime> {
        let timestamp = |t: OffsetDateTime| Timestamp::from_second(t.unix_timestamp()).ok();
        let after = timestamp(now)?;
        let next = match self {
            // Whatever the clock says by now, it had its time.
            Self::Once { .. } if last.is_some() => return None,
            Self::Once { at } => moment(at.parse().ok()?, zone).filter(|t| *t > after)?,
            Self::Every { every, unit } => {
                let step = Self::seconds(*every, *unit).max(MINUTE);
                let base = last.unwrap_or(now).unix_timestamp();
                let passed = (after.as_second() - base).max(0) / step;
                Timestamp::from_second(base + (passed + 1) * step).ok()?
            }
            Self::Daily { time } => days(after, time_of(time)?, zone, |_| true)?,
            Self::Weekly { days: chosen, time } => days(after, time_of(time)?, zone, |date| {
                chosen.iter().any(|d| d.weekday() == date.weekday())
            })?,
            Self::Monthly { day, time } => days(after, time_of(time)?, zone, |date| {
                date.day() == (*day).min(date.days_in_month())
            })?,
        };
        OffsetDateTime::from_unix_timestamp(next.as_second()).ok()
    }
}

/// The first time after `after` that is at `time` on such a day.
fn days(
    after: Timestamp,
    time: Time,
    zone: &TimeZone,
    such: impl Fn(Date) -> bool,
) -> Option<Timestamp> {
    // From the day before: a skipped time late in the evening is on the next.
    let mut date = after
        .to_zoned_datetime(zone.clone())
        .date()
        .yesterday()
        .ok()?;
    for _ in 0..70 {
        if such(date)
            && let Some(at) = moment(date.to_datetime(time), zone)
            && at > after
        {
            return Some(at);
        }
        date = date.checked_add(1.day()).ok()?;
    }
    None
}

/// The time zone with this name, such as `America/New_York`, and the name as
/// it is written.
pub fn zone(name: &str) -> ApiResult<(TimeZone, String)> {
    TimeZone::get(name)
        .ok()
        .and_then(|zone| {
            let name = zone.iana_name()?.to_owned();
            Some((zone, name))
        })
        .ok_or_else(|| ApiError::validation("time_zone: there is no such time zone"))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use time::format_description::well_known::Rfc3339;

    use super::*;

    fn at(text: &str) -> OffsetDateTime {
        OffsetDateTime::parse(text, &Rfc3339).unwrap()
    }

    /// The times it is due after a time, in UTC.
    fn due(schedule: &Schedule, zone_name: &str, after: &str, count: usize) -> Vec<String> {
        schedule.validate().unwrap();
        let (zone, _) = zone(zone_name).unwrap();
        let mut now = at(after);
        let mut last = None;
        let mut due = Vec::new();
        while due.len() < count
            && let Some(next) = schedule.next(now, last, &zone)
        {
            due.push(next.format(&Rfc3339).unwrap());
            (now, last) = (next, Some(next));
        }
        due
    }

    fn daily(time: &str) -> Schedule {
        Schedule::Daily { time: time.into() }
    }

    #[test]
    fn local_times_hold_across_daylight_saving_changes() {
        // Clocks go forward on 8 March 2026 at 02:00, and back on 1 November.
        assert_eq!(
            due(
                &daily("09:00"),
                "America/New_York",
                "2026-03-06T15:00:00Z",
                3
            ),
            [
                "2026-03-07T14:00:00Z",
                "2026-03-08T13:00:00Z",
                "2026-03-09T13:00:00Z"
            ]
        );
        // 02:30 is skipped that day: it runs at 03:30, and once.
        assert_eq!(
            due(
                &daily("02:30"),
                "America/New_York",
                "2026-03-07T08:00:00Z",
                2
            ),
            ["2026-03-08T07:30:00Z", "2026-03-09T06:30:00Z"]
        );
        // 01:30 comes twice: it runs at the first, and once.
        assert_eq!(
            due(
                &daily("01:30"),
                "America/New_York",
                "2026-10-31T06:00:00Z",
                2
            ),
            ["2026-11-01T05:30:00Z", "2026-11-02T06:30:00Z"]
        );
        // At midnight, in Chile: the day begins at 01:00.
        assert_eq!(
            due(
                &daily("00:00"),
                "America/Santiago",
                "2026-09-05T12:00:00Z",
                2
            ),
            ["2026-09-06T04:00:00Z", "2026-09-07T03:00:00Z"]
        );
        let once = Schedule::Once {
            at: "2026-07-01T12:00".into(),
        };
        assert_eq!(
            due(&once, "Europe/Berlin", "2026-03-01T00:00:00Z", 5),
            ["2026-07-01T10:00:00Z"]
        );
    }

    #[test]
    fn weeks_months_and_intervals() {
        let weekly = Schedule::Weekly {
            days: vec![DayOfWeek::Friday, DayOfWeek::Monday],
            time: "22:00".into(),
        };
        assert_eq!(
            due(&weekly, "UTC", "2026-01-05T22:00:00Z", 3),
            [
                "2026-01-09T22:00:00Z",
                "2026-01-12T22:00:00Z",
                "2026-01-16T22:00:00Z"
            ]
        );
        let monthly = Schedule::Monthly {
            day: 31,
            time: "01:00".into(),
        };
        assert_eq!(
            due(&monthly, "UTC", "2026-01-31T01:00:00Z", 3),
            [
                "2026-02-28T01:00:00Z",
                "2026-03-31T01:00:00Z",
                "2026-04-30T01:00:00Z"
            ]
        );
        // Hours are hours, whatever the clocks do; and a server that was off
        // for a while keeps the rhythm without making up for what it missed.
        let every = Schedule::Every {
            every: 6,
            unit: IntervalUnit::Hours,
        };
        let (berlin, _) = zone("Europe/Berlin").unwrap();
        assert_eq!(
            every.next(
                at("2026-03-29T13:10:00Z"),
                Some(at("2026-03-28T18:00:00Z")),
                &berlin
            ),
            Some(at("2026-03-29T18:00:00Z"))
        );
        assert_eq!(
            every.next(at("2026-01-01T00:00:00Z"), None, &berlin),
            Some(at("2026-01-01T06:00:00Z"))
        );
    }

    #[test]
    fn what_cannot_be_is_refused() {
        let every = |every, unit| Schedule::Every { every, unit };
        for wrong in [
            daily("24:00"),
            daily("2:00"),
            daily("02:00:30"),
            Schedule::Once {
                at: "2026-02-30T02:00".into(),
            },
            Schedule::Once {
                at: "2026-02-20".into(),
            },
            every(4, IntervalUnit::Minutes),
            every(0, IntervalUnit::Hours),
            every(u32::MAX, IntervalUnit::Hours),
            Schedule::Weekly {
                days: vec![],
                time: "02:00".into(),
            },
            Schedule::Monthly {
                day: 32,
                time: "02:00".into(),
            },
        ] {
            assert!(wrong.validate().is_err(), "{wrong:?}");
        }
        assert!(zone("Mars/Olympus").is_err());
        assert_eq!(zone("america/new_york").unwrap().1, "America/New_York");
        assert_eq!(zone("UTC").unwrap().1, "UTC");
    }
}
