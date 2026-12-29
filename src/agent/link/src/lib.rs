// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The agent's side of the connection to the server: proving who the device
//! is, staying connected, and coming back after every kind of failure.
//!
//! [`Link::run`] never gives up: it connects, keeps the connection alive, and
//! connects again. What an agent wants to say goes into its [`Outbox`] and
//! waits there while there is no connection; what must survive a restart goes
//! into its [`Queues`]. [`http`] makes the few plain
//! requests agents and the installer need, over the same [`net`]work path.

mod backoff;
pub mod http;
mod identity;
pub mod net;
mod outbox;
mod queue;
pub mod remote;
mod session;
pub mod terminal;

pub use backoff::share_of;
pub use identity::{Identity, write_private};
pub use outbox::Outbox;
pub use queue::Queues;
pub use session::{Event, Link, clock_ms, probe};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Address(String),
    #[error("cannot reach {host}: {reason}")]
    Unreachable { host: String, reason: String },
    #[error("{host} did not answer in time")]
    TimedOut { host: String },
    #[error("no secure connection to {host}: {reason}")]
    Tls { host: String, reason: String },
    #[error("unexpected answer from {host}: {reason}")]
    Protocol { host: String, reason: String },
    /// The server ended the connection, with this code.
    #[error("the server closed the connection ({0})")]
    Closed(u16),
    #[error("{path}: {reason}")]
    Identity { path: String, reason: String },
}

impl Error {
    /// The device was archived in Outpost.
    pub fn is_revoked(&self) -> bool {
        matches!(self, Self::Closed(wire::close::REVOKED))
    }
}
