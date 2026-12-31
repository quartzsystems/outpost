// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Whether a device's screen can be shown to somebody, and if not, why.

use std::{fmt, str::FromStr};

use crate::{OsFamily, ValidationError, device::text_enum};

text_enum!(
    /// Whether a device's screen can be shown.
    RemoteDesktopState("remote_desktop_state") {
        Ready = "ready",
        /// It has none.
        NoDesktop = "no_desktop",
        /// Somebody has to allow it in the device's settings.
        NeedsPermission = "needs_permission",
        /// Somebody at the device is asked when a session begins.
        NeedsConsent = "needs_consent",
        /// Not as the device is now.
        NotPossible = "not_possible",
        /// Outpost does not have it for this system yet.
        NotAvailable = "not_available",
        /// Its agent is from before it could say.
        AgentTooOld = "agent_too_old",
    }
);
text_enum!(
    /// What a Mac's settings have to allow.
    RemotePermission("remote_permission") {
        ScreenRecording = "screen_recording",
        Accessibility = "accessibility",
    }
);

impl RemotePermission {
    /// As the Mac's settings call it.
    pub const fn title(self) -> &'static str {
        match self {
            Self::ScreenRecording => "Screen Recording",
            Self::Accessibility => "Accessibility",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteDesktop {
    pub state: RemoteDesktopState,
    /// What is not allowed, also on one that can only be looked at.
    pub missing: Vec<RemotePermission>,
    /// As the device says it, for people.
    pub reason: String,
}

impl RemoteDesktop {
    /// What is known of a device that has said this, or nothing.
    pub fn of(os: OsFamily, said: Option<Self>) -> Self {
        said.unwrap_or_else(|| Self {
            state: match os {
                // Its agents could always do it, and say so since later.
                OsFamily::Windows => RemoteDesktopState::Ready,
                OsFamily::Macos => RemoteDesktopState::NotAvailable,
                OsFamily::Linux => RemoteDesktopState::AgentTooOld,
            },
            missing: Vec::new(),
            reason: String::new(),
        })
    }

    /// Whether a session can begin.
    pub const fn can_begin(&self) -> bool {
        matches!(
            self.state,
            RemoteDesktopState::Ready | RemoteDesktopState::NeedsConsent
        )
    }

    /// Why it cannot, or what to know before, in words for people.
    pub fn note(&self) -> Option<String> {
        let missing = || {
            let titles: Vec<_> = self.missing.iter().map(|p| p.title()).collect();
            titles.join(", ")
        };
        let text = match self.state {
            RemoteDesktopState::Ready if self.missing.is_empty() => return None,
            RemoteDesktopState::Ready => {
                format!(
                    "Can only be looked at. Needs permission on the Mac: {}",
                    missing()
                )
            }
            RemoteDesktopState::NoDesktop => "This device has no desktop".to_owned(),
            RemoteDesktopState::NeedsPermission => {
                format!("Needs permission on the Mac: {}", missing())
            }
            RemoteDesktopState::NeedsConsent => {
                "Somebody at the device is asked to allow it".to_owned()
            }
            RemoteDesktopState::NotPossible if !self.reason.is_empty() => self.reason.clone(),
            RemoteDesktopState::NotPossible => "This device's screen cannot be shown".to_owned(),
            RemoteDesktopState::NotAvailable => "Not available on macOS yet".to_owned(),
            RemoteDesktopState::AgentTooOld => {
                "The device's remote agent is too old for this. It updates itself soon.".to_owned()
            }
        };
        Some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_that_says_nothing_is_what_its_system_makes_it() {
        let of = |os| RemoteDesktop::of(os, None);
        assert!(of(OsFamily::Windows).can_begin());
        assert_eq!(of(OsFamily::Windows).note(), None);
        assert!(!of(OsFamily::Macos).can_begin() && !of(OsFamily::Linux).can_begin());
        let mac = of(OsFamily::Macos).note();
        assert_eq!(mac.as_deref(), Some("Not available on macOS yet"));
    }

    #[test]
    fn what_is_missing_is_named() {
        let mut mac = RemoteDesktop {
            state: RemoteDesktopState::NeedsPermission,
            missing: vec![
                RemotePermission::ScreenRecording,
                RemotePermission::Accessibility,
            ],
            reason: String::new(),
        };
        assert!(!mac.can_begin());
        assert_eq!(
            mac.note().as_deref(),
            Some("Needs permission on the Mac: Screen Recording, Accessibility")
        );
        mac.state = RemoteDesktopState::Ready;
        assert!(mac.can_begin() && mac.note().is_some());
    }
}
