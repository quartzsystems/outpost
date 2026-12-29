// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The viewer without its window: a session's connection and keys, what
//! arrives and when, and a viewer for tests and measurements that has no
//! window at all ([`headless`]).

pub mod connection;
pub mod headless;
pub mod link;
pub mod share;
pub mod stats;
mod transfers;

pub use connection::{Arrived, Command, Device, Event, Options, State, run};
pub use files::Progress;
pub use transfers::{Files, Going, Transfer};
