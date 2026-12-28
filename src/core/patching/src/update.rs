// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! How an update stands on a device.

use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

use crate::settings::{Classification, Mode, Settings, Wrong};

/// What Windows says of an update.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Needed,
    /// Installed, but for a restart.
    RestartNeeded,
    Installed,
}

/// What people are told of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Installed,
    /// It waits for its next span, or for a restart.
    Pending,
    /// A span to install it in has passed without that.
    Missing,
    /// Needed, and left to a person.
    NotDeployed,
    /// Needed, and named by an exclusion.
    Excluded,
}

macro_rules! texts {
    ($name:ident { $($variant:ident = $text:literal),+ }) => {
        impl $name {
            pub const ALL: &[Self] = &[$(Self::$variant),+];

            pub const fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $text),+ }
            }

            pub fn parse(text: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|v| v.as_str() == text)
            }
        }
    };
}

texts!(State { Needed = "needed", RestartNeeded = "restart_needed", Installed = "installed" });
texts!(Status {
    Installed = "installed", Pending = "pending", Missing = "missing",
    NotDeployed = "not_deployed", Excluded = "excluded"
});

/// How an update stands under a policy, or under none; `None` if it is not
/// even to be listed. `missed`: a span to install it in has passed.
pub fn status(
    policy: Option<&Settings>,
    classification: Classification,
    state: State,
    excluded: bool,
    missed: bool,
) -> Option<Status> {
    let mode = policy.map_or(Mode::AssessmentOnly, |p| p.mode(classification));
    Some(match (mode, state) {
        (Mode::DoNotDeploy, _) => return None,
        (_, State::Installed) => Status::Installed,
        (_, State::RestartNeeded) => Status::Pending,
        _ if excluded => Status::Excluded,
        (Mode::AssessmentOnly, _) => Status::NotDeployed,
        (Mode::Deploy, _) if missed => Status::Missing,
        (Mode::Deploy, _) => Status::Pending,
    })
}

/// The number of a Microsoft knowledge base article, which names an update.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Kb(pub i32);

impl fmt::Display for Kb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "KB{}", self.0)
    }
}

impl FromStr for Kb {
    type Err = Wrong;

    /// The letters may be left out.
    fn from_str(text: &str) -> Result<Self, Wrong> {
        let text = text.trim();
        let digits = match text.get(..2) {
            Some(letters) if letters.eq_ignore_ascii_case("kb") => text[2..].trim_start(),
            _ => text,
        };
        Some(digits)
            .filter(|d| (4..=9).contains(&d.len()) && d.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|d| d.parse().ok())
            .filter(|n| *n >= 1000)
            .map(Self)
            .ok_or_else(|| Wrong::new("kbs", format!("'{text}' is not a KB number")))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn a_status_follows_the_mode_the_exclusion_and_the_spans() {
        use Classification::{Drivers, Tools, Updates};
        let mut p = Settings::new(false);
        p.rules[6].mode = Mode::DoNotDeploy;
        let of = |c, state, excluded, missed| status(Some(&p), c, state, excluded, missed);
        let needed = State::Needed;
        assert_eq!(of(Tools, needed, false, false), None);
        assert_eq!(of(Tools, State::Installed, false, false), None);
        assert_eq!(of(Drivers, needed, false, true), Some(Status::NotDeployed));
        assert_eq!(of(Updates, needed, false, false), Some(Status::Pending));
        assert_eq!(of(Updates, needed, false, true), Some(Status::Missing));
        assert_eq!(of(Updates, needed, true, true), Some(Status::Excluded));
        // What is there is there, whoever put it there.
        for excluded in [false, true] {
            let installed = of(Updates, State::Installed, excluded, false);
            assert_eq!(installed, Some(Status::Installed));
            let restart = of(Drivers, State::RestartNeeded, excluded, true);
            assert_eq!(restart, Some(Status::Pending));
        }
        assert_eq!(
            status(None, Updates, needed, false, true),
            Some(Status::NotDeployed)
        );
    }

    #[test]
    fn a_kb_is_read_with_and_without_its_letters() {
        for text in ["KB5034441", "kb5034441", " 5034441 ", "KB 5034441"] {
            assert_eq!(text.parse::<Kb>().unwrap(), Kb(5_034_441), "{text}");
        }
        assert_eq!(Kb(5_034_441).to_string(), "KB5034441");
        for text in [
            "",
            "KB",
            "KB12",
            "5034441x",
            "KB99999999999",
            "€5034441",
            "-5034441",
        ] {
            assert!(text.parse::<Kb>().is_err(), "{text}");
        }
    }
}
