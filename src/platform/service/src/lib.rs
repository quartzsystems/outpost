// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The operating system's services: installing one, controlling it, and
//! being one.
//!
//! Windows has its service manager, macOS launchd and Linux systemd; the
//! agents and the installer see one [`Service`] with the same few verbs.

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod platform;
#[cfg(windows)]
#[path = "windows.rs"]
mod platform;

#[cfg(windows)]
pub mod os;
#[cfg(unix)]
mod unix;

#[cfg(windows)]
pub mod accounts;
#[cfg(windows)]
pub mod attention;
#[cfg(windows)]
pub mod awake;
pub mod contained;
#[cfg(windows)]
pub mod desktop;
#[cfg(target_os = "macos")]
pub mod desktops;
pub mod detached;
#[cfg(target_os = "linux")]
pub mod logins;
pub mod meeting;
#[cfg(windows)]
pub mod pnp;
#[cfg(windows)]
pub mod printer;
#[cfg(windows)]
pub mod protect;
#[cfg(windows)]
pub mod restart;
pub mod usage;
#[cfg(windows)]
pub mod wmi;

use std::path::{Path, PathBuf};

use tokio::sync::watch;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    /// The program was started by hand, not by the service manager.
    #[error("this program runs as a service; outpost-setup installs it")]
    NotAService,
    #[error("{0}")]
    Failed(String),
}

/// One of the agents, as a service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Service {
    /// Its program's name, without `.exe`.
    pub program: &'static str,
    /// Its name with the Windows service manager.
    pub windows_name: &'static str,
    /// Its launchd label.
    pub label: &'static str,
    /// As people see it.
    pub title: &'static str,
    pub description: &'static str,
}

pub const AGENT: Service = Service {
    program: "outpost-agent",
    windows_name: "OutpostAgent",
    label: "systems.quartz.outpost.agent",
    title: "Outpost Agent",
    description: "Connects this device to Outpost, which monitors and manages it.",
};

pub const REMOTE_AGENT: Service = Service {
    program: "outpost-remote-agent",
    windows_name: "OutpostRemoteAgent",
    label: "systems.quartz.outpost.remote-agent",
    title: "Outpost Remote Agent",
    description: "Connects this device to Outpost for remote desktop.",
};

pub const SERVICES: [Service; 2] = [AGENT, REMOTE_AGENT];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Missing,
    Stopped,
    Running,
}

impl Service {
    /// Registers the service, to start with the system and again whenever it
    /// fails. Replaces what an earlier installation registered.
    pub fn install(&self, places: &Places) -> Result<(), Error> {
        platform::install(self, &places.program(self))
    }

    pub fn start(&self) -> Result<(), Error> {
        platform::start(self)
    }

    /// Stops it and waits until it has. Fine if it is not running.
    pub fn stop(&self) -> Result<(), Error> {
        platform::stop(self)
    }

    /// Stops and unregisters it. Fine if there is none.
    pub fn remove(&self) -> Result<(), Error> {
        platform::stop(self)?;
        platform::remove(self)
    }

    pub fn state(&self) -> Result<State, Error> {
        platform::state(self)
    }

    /// Runs `work` as this service until it returns; true in the channel it
    /// is given asks it to. What it returns is the process's exit code:
    /// anything but 0 has the service manager start it again.
    pub fn run<F>(
        self,
        work: impl FnOnce(watch::Receiver<bool>) -> F + Send + 'static,
    ) -> Result<u8, Error>
    where
        F: Future<Output = u8>,
    {
        platform::run(self, work)
    }
}

/// The states of any of the system's services, in the order of `names`: on
/// Windows by their names with the service manager, on Linux of systemd's
/// units. macOS has no such thing to ask for.
#[cfg(not(target_os = "macos"))]
pub fn states(names: &[String]) -> Result<Vec<State>, Error> {
    platform::states(names)
}

#[cfg(target_os = "macos")]
pub fn states(_: &[String]) -> Result<Vec<State>, Error> {
    Err(Error::Failed("not on this system".into()))
}

/// Where everything is on this system.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Places {
    /// The agents' programs.
    pub programs: PathBuf,
    /// `device.toml`.
    pub config: PathBuf,
    /// What the agents remember, and their logs.
    pub state: PathBuf,
}

impl Places {
    pub fn standard() -> Self {
        platform::places()
    }

    pub fn program(&self, service: &Service) -> PathBuf {
        self.programs.join(executable(service.program))
    }

    pub fn identity(&self) -> PathBuf {
        self.config.join("device.toml")
    }

    /// Every directory of an installation, each once.
    pub fn directories(&self) -> Vec<&Path> {
        let mut all: Vec<&Path> = vec![&self.programs, &self.config];
        if self.state != self.config {
            all.push(&self.state);
        }
        all
    }
}

/// Whether this process may install services.
pub fn is_administrator() -> bool {
    platform::is_administrator()
}

/// A program's file name on this system.
pub fn executable(program: &str) -> String {
    format!("{program}{}", std::env::consts::EXE_SUFFIX)
}

/// Runs a tool of the system, for its output.
#[cfg(unix)]
fn tool(program: &str, args: &[&str]) -> Result<String, Error> {
    let out = std::process::Command::new(program)
        .args(args)
        .output()
        .map_err(|e| Error::Failed(format!("{program}: {e}")))?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let said = String::from_utf8_lossy(&out.stderr);
    let said = said.lines().next().unwrap_or("failed").trim().to_owned();
    Err(Error::Failed(format!(
        "{program} {}: {said}",
        args.first().unwrap_or(&"")
    )))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn there_is_no_such_service_until_one_is_installed() {
        let service = Service {
            program: "outpost-no-such-program",
            windows_name: "OutpostNoSuchService",
            label: "systems.quartz.outpost.no-such-service",
            ..AGENT
        };
        assert_eq!(service.state().unwrap(), State::Missing);
        service.stop().unwrap();
        service.remove().unwrap();
        assert!(service.start().is_err());
    }

    #[cfg(windows)]
    #[test]
    fn any_service_can_be_looked_at() {
        let names = ["EventLog", "OutpostNoSuchService"].map(str::to_owned);
        assert_eq!(states(&names).unwrap(), [State::Running, State::Missing]);
    }

    #[test]
    fn places_are_apart_from_the_servers() {
        let places = Places::standard();
        assert!(places.identity().ends_with("device.toml"));
        for dir in places.directories() {
            assert!(dir.is_absolute(), "{}", dir.display());
            assert_ne!(dir, Path::new("/etc/outpost"));
            assert_ne!(dir, Path::new("/var/lib/outpost"));
        }
    }
}
