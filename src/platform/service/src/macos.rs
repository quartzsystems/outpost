// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! launchd.

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    thread::sleep,
    time::Duration,
};

pub use crate::unix::{is_administrator, run};
use crate::{Error, Places, Service, State, tool};

pub fn places() -> Places {
    Places {
        programs: "/Library/Outpost".into(),
        config: "/Library/Application Support/Outpost".into(),
        state: "/Library/Application Support/Outpost".into(),
    }
}

fn definition_file(service: &Service) -> PathBuf {
    Path::new("/Library/LaunchDaemons").join(format!("{}.plist", service.label))
}

fn target(service: &Service) -> String {
    format!("system/{}", service.label)
}

/// The definition's text; the program's path is part of it.
fn definition(service: &Service) -> &'static str {
    if service.program == crate::REMOTE_AGENT.program {
        include_str!("../../../packaging/agents/systems.quartz.outpost.remote-agent.plist")
    } else {
        include_str!("../../../packaging/agents/systems.quartz.outpost.agent.plist")
    }
}

fn is_loaded(service: &Service) -> bool {
    tool("launchctl", &["print", &target(service)]).is_ok()
}

pub fn install(service: &Service, _program: &Path) -> Result<(), Error> {
    let file = definition_file(service);
    fs::write(&file, definition(service))?;
    // launchd refuses a definition others may write.
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644))?;
    Ok(())
}

pub fn start(service: &Service) -> Result<(), Error> {
    let file = definition_file(service);
    if is_loaded(service) {
        return tool("launchctl", &["kickstart", "-k", &target(service)]).map(drop);
    }
    // One an administrator disabled would not load.
    let _ = tool("launchctl", &["enable", &target(service)]);
    tool(
        "launchctl",
        &["bootstrap", "system", &file.display().to_string()],
    )
    .map(drop)
}

/// With `KeepAlive`, only unloading keeps it stopped.
pub fn stop(service: &Service) -> Result<(), Error> {
    if !is_loaded(service) {
        return Ok(());
    }
    // It answers before the process has ended, sometimes with an error.
    let result = tool("launchctl", &["bootout", &target(service)]);
    for _ in 0..200 {
        if !is_loaded(service) {
            return Ok(());
        }
        sleep(Duration::from_millis(200));
    }
    result?;
    Err(Error::Failed(format!("{} does not stop", service.label)))
}

pub fn remove(service: &Service) -> Result<(), Error> {
    if service.program == crate::REMOTE_AGENT.program {
        crate::desktops::remove()?;
        crate::desktops::forget_all_in_keychain();
    }
    match fs::remove_file(definition_file(service)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

pub fn state(service: &Service) -> Result<State, Error> {
    if !definition_file(service).exists() {
        return Ok(State::Missing);
    }
    let running = tool("launchctl", &["print", &target(service)])
        .is_ok_and(|text| text.lines().any(|l| l.trim() == "state = running"));
    Ok(if running {
        State::Running
    } else {
        State::Stopped
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_definition_starts_its_own_program_where_it_is_installed() {
        for service in crate::SERVICES {
            let text = definition(&service);
            let program = places().program(&service);
            assert!(text.contains(&format!("<string>{}</string>", program.display())));
            assert!(text.contains(&format!("<string>{}</string>", service.label)));
        }
    }
}
