// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! `outpost-setup uninstall`.

use std::{fs, io, path::Path};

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
    // Before anything is deleted: the record of it is in there. No agent and
    // no server is needed for it.
    if let Some(updater) = updates::system() {
        give_back(&*updater, &from.state)?;
    }
    #[cfg(windows)]
    {
        // The agent takes it away itself, unless it was killed.
        if let Err(e) = service::printer::remove(&from.state.join("printing")) {
            voice.say(&format!("Outpost Remote Printer may still be there: {e}"));
        }
        step_out(from)?;
        crate::places::unlist().doing("removing the installed app's entry")?;
    }
    for dir in from.directories() {
        match remove(dir) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                return Err(e).doing(format!("removing {}", dir.display()));
            }
            _ => {}
        }
    }
    voice.say("The Outpost agents are removed.");
    Ok(())
}

/// What the agent had running in people's sessions ends with it, but Windows
/// removes no program before that is through.
fn remove(dir: &Path) -> io::Result<()> {
    for _ in 0..20 {
        match fs::remove_dir_all(dir) {
            Err(e) if cfg!(windows) && e.kind() == io::ErrorKind::PermissionDenied => {}
            done => return done,
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    fs::remove_dir_all(dir)
}

/// Has the system manage its own updates again, exactly as it did before
/// Outpost took that over.
fn give_back(updater: &dyn updates::Updater, state: &Path) -> Result<(), Failure> {
    let directory = updates::record_directory(state);
    updates::Record::new(&directory)
        .restore(updater)
        .map(|_| ())
        .map_err(|e| {
            Failure::new(format!(
                "cannot put the system's update settings back as they were, so nothing was \
                 deleted: {e}. Run this again; what they were is in {}",
                directory.display()
            ))
        })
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use patching::SystemConfiguration;
    use updates::{Record, Setting, Updater, Value, fake::Fake};

    use super::*;

    #[test]
    fn the_systems_own_updating_is_given_back_from_the_record() {
        let state = tempfile::tempdir().unwrap();
        let fake = Fake::new([]);
        fake.write(Setting::NoAutoUpdate, Some(&Value::number(0)))
            .unwrap();
        let before: Vec<_> = Setting::ALL.map(|s| fake.read(s).unwrap()).into();
        let directory = updates::record_directory(state.path());
        fs::create_dir_all(&directory).unwrap();
        let ours = SystemConfiguration {
            user_can_check: false,
            auto_update: false,
            auto_reboot: false,
        };
        assert!(Record::new(&directory).apply(&fake, ours).unwrap().changed);
        assert_ne!(before, Setting::ALL.map(|s| fake.read(s).unwrap()));
        // Also a second time, as after an interruption.
        for _ in 0..2 {
            give_back(&fake, state.path()).unwrap();
            assert_eq!(before, Setting::ALL.map(|s| fake.read(s).unwrap()));
        }

        // A record nobody can read stops it before anything is deleted.
        fs::write(directory.join("windows-update-before.json"), "{").unwrap();
        assert!(give_back(&fake, state.path()).is_err());
    }
}
