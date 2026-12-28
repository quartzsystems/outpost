// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What an update policy says, when it is due, and what that makes of an
//! update on a device.
//!
//! The server stores [`Settings`] and refuses ones that make no sense
//! ([`Settings::check`]). They travel to the device as they are, where the
//! agent acts on them by its own clock. Both ask [`status`] how an update
//! stands, so they cannot disagree.

mod schedule;
mod settings;
mod update;

pub use schedule::{DayOfWeek, Repeat, Schedule, Span, Which};
pub use settings::{
    Classification, FORMAT, Mode, Reboot, Rule, Settings, SystemConfiguration, Wrong,
};
pub use update::{Kb, State, Status, status};
