// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What both agents' processes are made of.
//!
//! The service manager starts an agent's program, which then is a supervisor:
//! it starts the same program again as a **worker**, which does everything
//! else. The supervisor only keeps a worker running, tries out new versions
//! and goes back to the old one if they do not connect
//! ([`supervisor`]). A worker asks for an update by saying so on its standard
//! output, and ends when its standard input does ([`worker`]).

mod log;
mod supervisor;
mod uninstall;
mod worker;

use std::{path::PathBuf, pin::Pin, process::ExitCode};

use link::{Outbox, Queues};
use service::{Places, Service};
use signing::Role;
use tokio::sync::{mpsc, watch};
use wire::{Policy, server_message};

pub use uninstall::uninstall;

/// What makes an agent this one and not the other.
#[derive(Clone, Copy)]
pub struct Agent {
    pub service: Service,
    pub role: Role,
    /// Looks up what it reports about the device, if it does: when it
    /// connects, and once a minute after that.
    pub facts: Option<fn() -> wire::Facts>,
    /// Watches over the device, if it does, for as long as the worker runs.
    pub monitor: Option<fn(Monitoring) -> Monitor>,
    /// Do what the server asks for, for as long as the worker runs.
    pub commands: &'static [fn(Commands) -> Monitor],
    /// Has remote desktop sessions, if it does, for as long as the worker runs.
    pub sessions: Option<fn(Sessions) -> Monitor>,
    /// Its worker is to reach the whole system: files, and what others run.
    /// Under systemd it is started outside of the service's sandbox then.
    pub is_outside: bool,
    /// What the program does when it is started as `helper`, with the rest of
    /// its arguments.
    pub helper: Option<fn(&[String]) -> ExitCode>,
}

pub type Monitor = Pin<Box<dyn Future<Output = ()> + Send>>;

/// How a device stands with its updates, for the checks that ask.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Patched {
    /// How many updates are missing.
    pub missing: usize,
    /// Since when the first of them is, in seconds since 1970; 0: none is.
    pub missing_since: i64,
    /// Since when a restart is pending; 0: none is.
    pub restart_pending_since: i64,
}

/// What monitoring works with.
pub struct Monitoring {
    /// For what counts only now.
    pub outbox: Outbox,
    /// For what must reach the server in any case.
    pub queues: Queues,
    /// The directory for what it wants to remember.
    pub state: PathBuf,
    /// The policy that applies, `None` until there was one.
    pub policy: watch::Receiver<Option<Policy>>,
    /// `None` until that is known.
    pub patched: watch::Receiver<Option<Patched>>,
    pub news: mpsc::UnboundedReceiver<News>,
}

/// What carrying out the server's commands works with.
pub struct Commands {
    pub outbox: Outbox,
    pub queues: Queues,
    /// The directory for what it has to remember.
    pub state: PathBuf,
    /// `device.toml`: who may command this device.
    pub identity: PathBuf,
    /// This agent's version.
    pub version: String,
    /// The policy that applies, `None` until there was one.
    pub policy: watch::Receiver<Option<Policy>>,
    /// The device was archived in Outpost.
    pub revoked: watch::Receiver<bool>,
    /// Whether the server is reached now.
    pub connected: watch::Receiver<bool>,
    /// What the server says, its commands among it.
    pub messages: mpsc::UnboundedReceiver<server_message::Body>,
    /// For who works on updates to say how they stand.
    pub patched: watch::Sender<Option<Patched>>,
    /// Whether anything is under way: an update waits until nothing is.
    pub busy: watch::Sender<bool>,
}

/// What remote desktop sessions work with. Not [`Commands`]: the queues in
/// the state directory are the other agent's.
pub struct Sessions {
    pub outbox: Outbox,
    /// The directory for what it has to remember.
    pub state: PathBuf,
    /// `device.toml`: who may command this device.
    pub identity: PathBuf,
    /// This agent's version.
    pub version: String,
    /// The policy that applies, `None` until there was one.
    pub policy: watch::Receiver<Option<Policy>>,
    /// The device was archived in Outpost.
    pub revoked: watch::Receiver<bool>,
    pub messages: mpsc::UnboundedReceiver<server_message::Body>,
    /// Whether anybody is connected: an update waits until nobody is.
    pub busy: watch::Sender<bool>,
}

/// What happens to the connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum News {
    Connected,
    Disconnected,
    /// The server wants live samples this many seconds apart; 0: no longer.
    Stream(u32),
    InventoryWanted,
}

/// Exits with this to be started again, as the new version.
const RESTART: u8 = 3;

impl Agent {
    /// The agent's `main`.
    pub fn main(self) -> ExitCode {
        let arguments: Vec<String> = std::env::args().skip(1).collect();
        match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
            [] => match self.supervise() {
                Ok(code) => ExitCode::from(code),
                Err(e) => {
                    eprintln!("{}: {e}", self.service.program);
                    ExitCode::FAILURE
                }
            },
            ["worker"] => {
                log::to_stderr();
                match worker::run(self, &Places::standard()) {
                    Ok(()) => ExitCode::SUCCESS,
                    Err(e) => {
                        tracing::error!(error = %e, "the agent cannot run");
                        ExitCode::FAILURE
                    }
                }
            }
            ["helper", ..] if self.helper.is_some() => {
                log::to_stderr();
                self.helper
                    .map_or(ExitCode::FAILURE, |help| help(&arguments[1..]))
            }
            ["--version"] => {
                println!("{} {}", self.service.program, release::LONG_VERSION);
                ExitCode::SUCCESS
            }
            _ => {
                eprintln!(
                    "{} runs as a service; outpost-setup installs it.\n\
                     Its only option is --version.",
                    self.service.program
                );
                ExitCode::from(2)
            }
        }
    }

    fn supervise(self) -> Result<u8, service::Error> {
        let places = Places::standard();
        let program = std::env::current_exe()?;
        self.service.run(move |stop| async move {
            let log = log::Log::open(&places, self.service.program);
            log.receive_ours();
            tracing::info!(version = release::LONG_VERSION, "starting");
            let supervisor = supervisor::Supervisor {
                program,
                arguments: vec!["worker".into()],
                memory: worker::memory(&places, self.service.program),
                log,
                limits: supervisor::Limits::default(),
                outside_of: self.is_outside.then_some(self.service),
            };
            supervisor.run(stop).await
        })
    }
}
