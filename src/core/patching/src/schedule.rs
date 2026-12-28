// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! When something is due, in a device's local time.

use jiff::{
    Timestamp, ToSpan,
    civil::{Date, Time, Weekday},
    tz::TimeZone,
};
use serde::{Deserialize, Serialize};
#[cfg(feature = "openapi")]
use utoipa::ToSchema;

use crate::settings::Wrong;

/// The most days a monthly schedule may be put off by.
const MAX_DAYS_AFTER: u8 = 27;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema), schema(as = UpdateDayOfWeek))]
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

/// Which of a month's Tuesdays, for instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema), schema(as = UpdateWhichWeek))]
#[serde(rename_all = "snake_case")]
pub enum Which {
    First,
    Second,
    Third,
    Fourth,
    Last,
}

/// The days something is due on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema), schema(as = UpdateRepeat))]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Repeat {
    Daily,
    Weekly {
        days: Vec<DayOfWeek>,
    },
    MonthlyOnDay {
        /// 1 to 31. In a shorter month, its last day.
        day: u8,
    },
    MonthlyOnWeekday {
        which: Which,
        weekday: DayOfWeek,
        /// So many days after that, 0 to 27.
        days_after: u8,
    },
}

/// Days, and the time of day between which work may start, in local time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema), schema(as = UpdateSchedule))]
#[serde(deny_unknown_fields)]
pub struct Schedule {
    pub repeat: Repeat,
    /// Such as `01:00`.
    pub from: String,
    /// Such as `04:00`. Not later than `from`: on the next day.
    pub to: String,
}

/// One time a schedule is due.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Span {
    pub start: Timestamp,
    pub end: Timestamp,
}

impl Span {
    pub fn contains(&self, now: Timestamp) -> bool {
        self.start <= now && now < self.end
    }
}

fn time_of(text: &str) -> Option<Time> {
    (text.len() == 5 && text.as_bytes()[2] == b':')
        .then(|| text.parse().ok())
        .flatten()
}

impl Which {
    fn in_month(self, month: Date, weekday: Weekday) -> Option<Date> {
        let nth = match self {
            Self::First => 1,
            Self::Second => 2,
            Self::Third => 3,
            Self::Fourth => 4,
            Self::Last => -1,
        };
        month.nth_weekday_of_month(nth, weekday).ok()
    }
}

impl Repeat {
    fn falls_on(&self, date: Date) -> bool {
        match self {
            Self::Daily => true,
            Self::Weekly { days } => days.iter().any(|d| d.weekday() == date.weekday()),
            Self::MonthlyOnDay { day } => {
                i16::from(date.day()) == i16::from(*day).min(date.days_in_month().into())
            }
            Self::MonthlyOnWeekday {
                which,
                weekday,
                days_after,
            } => {
                // It may have been put off into the next month.
                date.checked_sub(i64::from(*days_after).days())
                    .is_ok_and(|d| which.in_month(d, weekday.weekday()) == Some(d))
            }
        }
    }
}

impl Schedule {
    pub fn check(&self, field: &'static str) -> Result<(), Wrong> {
        let wrong = |detail: &str| Err(Wrong::new(field, detail));
        if time_of(&self.from).is_none() || time_of(&self.to).is_none() {
            return wrong("times must be like 01:00");
        }
        if self.from == self.to {
            return wrong("must end at another time than it starts");
        }
        match &self.repeat {
            Repeat::Weekly { days } if days.is_empty() || days.len() > 7 => {
                wrong("choose at least one day of the week")
            }
            Repeat::MonthlyOnDay { day } if !(1..=31).contains(day) => {
                wrong("the day must be 1 to 31")
            }
            Repeat::MonthlyOnWeekday { days_after, .. } if *days_after > MAX_DAYS_AFTER => {
                wrong("must be at most 27 days after")
            }
            _ => Ok(()),
        }
    }

    /// The span that begins on `date`, if one does. Local times hold across
    /// daylight saving changes; a span that such a change would leave empty
    /// lasts as long as it usually does.
    fn on(&self, date: Date, zone: &TimeZone) -> Option<Span> {
        if !self.repeat.falls_on(date) {
            return None;
        }
        let (from, to) = (time_of(&self.from)?, time_of(&self.to)?);
        let last = if to > from {
            date
        } else {
            date.tomorrow().ok()?
        };
        let at = |date: Date, time| {
            Some(
                date.to_datetime(time)
                    .to_zoned_datetime(zone.clone())
                    .ok()?
                    .timestamp(),
            )
        };
        let start = at(date, from)?;
        let mut end = at(last, to)?;
        if end <= start {
            let usual = last.to_datetime(to).since(date.to_datetime(from)).ok()?;
            end = start.checked_add(usual.to_duration(date).ok()?).ok()?;
        }
        Some(Span { start, end })
    }

    /// The span that is open at `now`, or the next one.
    pub fn next(&self, now: Timestamp, zone: &TimeZone) -> Option<Span> {
        // One that began yesterday may still be open.
        let mut date = now
            .to_zoned_datetime(zone.clone())
            .date()
            .yesterday()
            .ok()?;
        // A weekday put off by days is at most two months away.
        for _ in 0..100 {
            if let Some(span) = self.on(date, zone).filter(|s| s.end > now) {
                return Some(span);
            }
            date = date.tomorrow().ok()?;
        }
        None
    }

    /// The latest span that is over at `now`.
    pub fn last(&self, now: Timestamp, zone: &TimeZone) -> Option<Span> {
        let mut date = now.to_zoned_datetime(zone.clone()).date();
        for _ in 0..100 {
            if let Some(span) = self.on(date, zone).filter(|s| s.end <= now) {
                return Some(span);
            }
            date = date.yesterday().ok()?;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn schedule(repeat: Repeat, from: &str, to: &str) -> Schedule {
        let s = Schedule {
            repeat,
            from: from.into(),
            to: to.into(),
        };
        s.check("install").unwrap();
        s
    }

    fn next(s: &Schedule, zone: &str, now: &str) -> (String, String) {
        let span = s
            .next(now.parse().unwrap(), &TimeZone::get(zone).unwrap())
            .unwrap();
        (span.start.to_string(), span.end.to_string())
    }

    fn pair(a: &str, b: &str) -> (String, String) {
        (a.into(), b.into())
    }

    #[test]
    fn a_span_is_open_until_it_ends_and_may_pass_midnight() {
        let s = schedule(Repeat::Daily, "22:00", "02:00");
        assert_eq!(
            next(&s, "UTC", "2026-03-05T01:59:59Z"),
            pair("2026-03-04T22:00:00Z", "2026-03-05T02:00:00Z")
        );
        assert_eq!(
            next(&s, "UTC", "2026-03-05T02:00:00Z"),
            pair("2026-03-05T22:00:00Z", "2026-03-06T02:00:00Z")
        );
        let last = s
            .last("2026-03-05T02:00:00Z".parse().unwrap(), &TimeZone::UTC)
            .unwrap();
        assert_eq!(last.start.to_string(), "2026-03-04T22:00:00Z");
        assert!(!last.contains(last.end) && last.contains(last.start));
    }

    #[test]
    fn local_times_hold_across_daylight_saving_changes() {
        let s = schedule(Repeat::Daily, "01:00", "04:00");
        // Clocks go forward on 8 March 2026 at 02:00: an hour less.
        assert_eq!(
            next(&s, "America/New_York", "2026-03-08T05:00:00Z"),
            pair("2026-03-08T06:00:00Z", "2026-03-08T08:00:00Z")
        );
        // And back on 1 November: an hour more.
        assert_eq!(
            next(&s, "America/New_York", "2026-11-01T04:30:00Z"),
            pair("2026-11-01T05:00:00Z", "2026-11-01T09:00:00Z")
        );
        // The whole span is skipped that night: it is an hour later, and as
        // long as ever.
        let s = schedule(Repeat::Daily, "02:00", "03:00");
        assert_eq!(
            next(&s, "America/New_York", "2026-03-08T05:00:00Z"),
            pair("2026-03-08T07:00:00Z", "2026-03-08T08:00:00Z")
        );
    }

    #[test]
    fn weeks_and_months() {
        let sundays = Repeat::Weekly {
            days: vec![DayOfWeek::Sunday],
        };
        assert_eq!(
            next(
                &schedule(sundays, "01:00", "04:00"),
                "UTC",
                "2026-03-02T00:00:00Z"
            )
            .0,
            "2026-03-08T01:00:00Z"
        );
        let day_31 = schedule(Repeat::MonthlyOnDay { day: 31 }, "01:00", "04:00");
        assert_eq!(
            next(&day_31, "UTC", "2026-02-01T00:00:00Z").0,
            "2026-02-28T01:00:00Z"
        );
        // The second Tuesday of March 2026 is the 10th.
        let patch_day = |days_after| Repeat::MonthlyOnWeekday {
            which: Which::Second,
            weekday: DayOfWeek::Tuesday,
            days_after,
        };
        assert_eq!(
            next(
                &schedule(patch_day(3), "01:00", "04:00"),
                "UTC",
                "2026-03-01T00:00:00Z"
            )
            .0,
            "2026-03-13T01:00:00Z"
        );
        // Put off into the next month: from the 10th of February by 27 days.
        assert_eq!(
            next(
                &schedule(patch_day(27), "01:00", "04:00"),
                "UTC",
                "2026-03-01T00:00:00Z"
            )
            .0,
            "2026-03-09T01:00:00Z"
        );
        let last_friday = Repeat::MonthlyOnWeekday {
            which: Which::Last,
            weekday: DayOfWeek::Friday,
            days_after: 0,
        };
        assert_eq!(
            next(
                &schedule(last_friday, "01:00", "04:00"),
                "UTC",
                "2026-03-01T00:00:00Z"
            )
            .0,
            "2026-03-27T01:00:00Z"
        );
    }

    #[test]
    fn what_cannot_be_is_refused() {
        let s = |repeat, from: &str, to: &str| Schedule {
            repeat,
            from: from.into(),
            to: to.into(),
        };
        for wrong in [
            s(Repeat::Daily, "1:00", "04:00"),
            s(Repeat::Daily, "01:00", "24:00"),
            s(Repeat::Daily, "01:00", "01:00"),
            s(Repeat::Weekly { days: vec![] }, "01:00", "04:00"),
            s(Repeat::MonthlyOnDay { day: 0 }, "01:00", "04:00"),
            s(
                Repeat::MonthlyOnWeekday {
                    which: Which::First,
                    weekday: DayOfWeek::Monday,
                    days_after: 28,
                },
                "01:00",
                "04:00",
            ),
        ] {
            assert!(wrong.check("install").is_err(), "{wrong:?}");
        }
    }
}
