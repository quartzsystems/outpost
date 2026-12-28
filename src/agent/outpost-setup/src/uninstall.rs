// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! `outpost-setup uninstall`.

use std::{fs, io};

use service::{Places, SERVICES};

use crate::{Doing, Failure, Voice};

/// Removes everything `install` made. The device stays in Outpost, offline,
/// until somebody archives it there.
pub fn run(voice: Voice, from: &Places) -> Result<(), Failure> {
    if voice.can_ask() {
        let answer = voice.ask("Remove the Outpost agents from this device? [y/N]")?;
        if !answer.eq_ignore_ascii_case("y") && !answer.eq_ignore_ascii_case("yes") {
            return Err(Failure::new("nothing was removed"));
        }
    }
    for service in SERVICES {
        service.remove()?;
    }
    #[cfg(windows)]
    {
        step_out(from)?;
        crate::places::unlist().doing("removing the installed app's entry")?;
    }
    for dir in from.directories() {
        match fs::remove_dir_all(dir) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                return Err(e).doing(format!("removing {}", dir.display()));
            }
            _ => {}
        }
    }
    voice.say("The Outpost agents are removed.");
    Ok(())
}

/// Windows deletes no program that runs, but renames it: this one goes to the
/// directory for temporary files, and from there once it has ended.
#[cfg(windows)]
fn step_out(from: &Places) -> Result<(), Failure> {
    use std::{os::windows::process::CommandExt, process::Command};

    const NO_WINDOW: u32 = 0x0800_0000;

    let me = std::env::current_exe().doing("finding this program")?;
    let inside = me
        .parent()
        .and_then(|dir| dir.canonicalize().ok())
        .is_some_and(|dir| from.programs.canonicalize().is_ok_and(|p| p == dir));
    if !inside {
        return Ok(());
    }
    // The system's own, which only administrators write to.
    let system = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let system = std::path::Path::new(&system);
    let name = format!("outpost-setup-{}.exe", std::process::id());
    let there = system.join("Temp").join(&name);
    fs::rename(&me, &there).doing("moving this program out of the way")?;
    Command::new(system.join(r"System32\cmd.exe"))
        .current_dir(system.join("Temp"))
        .raw_arg(format!("/d /c ping -n 4 127.0.0.1 >nul & del /f /q {name}"))
        .creation_flags(NO_WINDOW)
        .spawn()
        .doing("removing this program")?;
    Ok(())
}
