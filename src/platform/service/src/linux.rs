// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! systemd.

use std::{
    fs,
    path::{Path, PathBuf},
};

pub use crate::unix::{is_administrator, run};
use crate::{Error, Places, Service, State, tool};

pub fn places() -> Places {
    Places {
        programs: "/opt/outpost-agent".into(),
        config: "/etc/outpost-agent".into(),
        state: "/var/lib/outpost-agent".into(),
    }
}

fn unit(service: &Service) -> String {
    format!("{}.service", service.program)
}

fn unit_file(service: &Service) -> PathBuf {
    Path::new("/etc/systemd/system").join(unit(service))
}

/// The unit's text; the program's path is part of it.
fn definition(service: &Service) -> &'static str {
    if service.program == crate::REMOTE_AGENT.program {
        include_str!("../../../packaging/agents/outpost-remote-agent.service")
    } else {
        include_str!("../../../packaging/agents/outpost-agent.service")
    }
}

pub fn install(service: &Service, _program: &Path) -> Result<(), Error> {
    if !Path::new("/run/systemd/system").exists() {
        return Err(Error::Failed("this system does not run systemd".into()));
    }
    fs::write(unit_file(service), definition(service))?;
    tool("systemctl", &["daemon-reload"])?;
    tool("systemctl", &["enable", "--quiet", &unit(service)])?;
    Ok(())
}

pub fn start(service: &Service) -> Result<(), Error> {
    if !unit_file(service).exists() {
        return Err(Error::Failed(format!("there is no {}", unit(service))));
    }
    tool("systemctl", &["restart", &unit(service)]).map(drop)
}

pub fn stop(service: &Service) -> Result<(), Error> {
    if !unit_file(service).exists() {
        return Ok(());
    }
    tool("systemctl", &["stop", &unit(service)]).map(drop)
}

pub fn remove(service: &Service) -> Result<(), Error> {
    let file = unit_file(service);
    if !file.exists() {
        return Ok(());
    }
    tool("systemctl", &["disable", "--quiet", &unit(service)])?;
    fs::remove_file(file)?;
    tool("systemctl", &["daemon-reload"])?;
    // Forgets that it ever failed; an error only means that it did not.
    let _ = tool("systemctl", &["reset-failed", &unit(service)]);
    Ok(())
}

pub fn state(service: &Service) -> Result<State, Error> {
    if !unit_file(service).exists() {
        return Ok(State::Missing);
    }
    Ok(
        match tool("systemctl", &["is-active", "--quiet", &unit(service)]) {
            Ok(_) => State::Running,
            Err(_) => State::Stopped,
        },
    )
}

pub fn states(names: &[String]) -> Result<Vec<State>, Error> {
    let mut args = vec!["show", "--property=LoadState,ActiveState", "--"];
    args.extend(names.iter().map(String::as_str));
    let states = read_states(&tool("systemctl", &args)?);
    if states.len() == names.len() {
        Ok(states)
    } else {
        Err(Error::Failed("systemctl left something out".into()))
    }
}

/// A block of lines for each unit, with an empty line between them.
fn read_states(shown: &str) -> Vec<State> {
    shown
        .trim()
        .split("\n\n")
        .map(|unit| {
            let is = |line: &str| unit.lines().any(|l| l == line);
            if is("ActiveState=active") || is("ActiveState=reloading") {
                State::Running
            } else if is("LoadState=not-found") {
                State::Missing
            } else {
                State::Stopped
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units_are_told_apart() {
        let shown = "LoadState=loaded\nActiveState=active\n\n\
                     LoadState=not-found\nActiveState=inactive\n\n\
                     LoadState=loaded\nActiveState=failed\n";
        assert_eq!(
            read_states(shown),
            [State::Running, State::Missing, State::Stopped]
        );
    }

    #[test]
    fn each_unit_starts_its_own_program_where_it_is_installed() {
        for service in crate::SERVICES {
            let program = places().program(&service);
            let line = format!("ExecStart={}\n", program.display());
            assert!(definition(&service).contains(&line), "{line}");
        }
    }
}
