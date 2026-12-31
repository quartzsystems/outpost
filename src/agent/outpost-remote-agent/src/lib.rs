// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The agent behind remote desktop.
//!
//! It is two processes. The service ([`orders`], [`session`]) speaks with the
//! server: it takes orders the server has signed, and holds a session's
//! connection and its keys. A service has no screen, so for each session it
//! starts the same program again as a **helper** ([`helper`]) in the logon
//! session that has the console. The helper captures, encodes, and does
//! what the viewer's mouse and keyboard do; it speaks with the service only,
//! through its standard input and output, and ends when that does.
//!
//! Where a helper runs is a [`Stage`], and what it works with a [`Kit`]: the
//! real ones, or for tests ones without a screen.

mod abilities;
mod at_device;
mod consent;
mod console;
mod credentials;
#[cfg(any(unix, test))]
mod device_key;
mod glance;
mod hearing;
pub mod helper;
mod kit;
mod meeting;
mod orders;
mod outgoing;
mod printing;
mod records;
mod session;
mod shots;
mod show;
mod shown;
mod stage;
mod switches;
mod transfers;

pub use consent::Person;
pub use console::{Screen, kit};
pub use kit::{
    Board, Closed, Desk, Held, Kit, Lost, Missing, OnPanel, Pressed, Pretend, Seen, Showing, Tell,
    Told,
};
pub use orders::{sessions, sessions_on};
pub use printing::{Printed, Printer};
pub use stage::{Helper, InProcess, Paper, PretendSession, Stage};

use wire::pipe;
