// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Restarting Windows, also into safe mode with networking, and never staying
//! there: what sets it leaves a note, and whoever finds that note takes the
//! setting back first of all.

#![allow(unsafe_code)]

use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, Output},
};

use windows_registry::LOCAL_MACHINE;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CLEANBOOT};

use crate::{Service, os};

/// The services that start in safe mode with networking.
const STARTS_THERE: &str = r"SYSTEM\CurrentControlSet\Control\SafeBoot\Network";
const NOTE: &str = "safe-mode";

/// One of Windows' own programs, wherever the working directory is.
fn system(program: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    PathBuf::from(root).join("System32").join(program)
}

fn run<S: AsRef<OsStr>>(program: &str, arguments: &[S]) -> io::Result<Output> {
    Command::new(system(program)).args(arguments).output()
}

/// What a program that failed said, on one line.
fn failure(program: &str, output: &Output) -> io::Error {
    let text = [&output.stdout[..], &output.stderr[..]].concat();
    let text = String::from_utf8_lossy(&text);
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    io::Error::other(format!("{program}: {line}"))
}

/// Restarts in a moment, whatever is open: there is time to say so.
pub fn restart() -> io::Result<()> {
    // "Other, planned".
    let output = run("shutdown.exe", &["/r", "/f", "/t", "3", "/d", "p:0:0"])?;
    if output.status.success() {
        Ok(())
    } else {
        Err(failure("shutdown", &output))
    }
}

/// Whether Windows was started in safe mode, of any kind.
pub fn in_safe_mode() -> bool {
    // SAFETY: takes a number and returns one.
    unsafe { GetSystemMetrics(SM_CLEANBOOT) != 0 }
}

/// Whether this device would come back from safe mode by itself; if not, why,
/// for people.
pub fn may_use_safe_mode() -> Result<(), String> {
    let wireless = LOCAL_MACHINE
        .open(format!(r"{STARTS_THERE}\Wlansvc"))
        .is_ok();
    if !os::has_lasting_network(wireless) {
        return Err(
            "it has no wired network, and no wireless one that safe mode could connect to".into(),
        );
    }
    let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    let output = run(
        "manage-bde.exe",
        &["-status", &drive, "-protectionaserrorlevel"],
    );
    match output.map(|o| o.status.code()) {
        // Without BitLocker there is no such program.
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Ok(Some(1)) => Ok(()),
        Ok(Some(0)) => Err("BitLocker protects its disk and would ask for the recovery key".into()),
        _ => Err("it cannot be told whether BitLocker would ask for the recovery key".into()),
    }
}

/// The setting that has Windows start in safe mode, and the note about it.
pub struct SafeMode {
    note: PathBuf,
}

impl SafeMode {
    /// With its note in this directory.
    pub fn new(directory: &Path) -> Self {
        Self {
            note: directory.join(NOTE),
        }
    }

    /// From the next start on, Windows starts in safe mode with networking,
    /// with these services. All of it or nothing.
    pub fn set(&self, services: &[Service]) -> io::Result<()> {
        // First of all, and on the disk: whatever happens from here on is
        // taken back.
        let mut note = File::create(&self.note)?;
        for service in services {
            writeln!(note, "{}", service.windows_name)?;
        }
        note.sync_all()?;
        let done = (|| {
            for service in services {
                LOCAL_MACHINE
                    .create(format!(r"{STARTS_THERE}\{}", service.windows_name))
                    .and_then(|key| key.set_string("", "Service"))
                    .map_err(io::Error::other)?;
            }
            let set = ["/set", "{current}", "safeboot", "network"];
            let output = run("bcdedit.exe", &set)?;
            if output.status.success() {
                Ok(())
            } else {
                Err(failure("bcdedit", &output))
            }
        })();
        if done.is_err() {
            self.clear()?;
        }
        done
    }

    /// Takes back what [`Self::set`] did, if it did; whether it had. In safe
    /// mode the services may still start again, until the next start.
    pub fn clear(&self) -> io::Result<bool> {
        let services = match fs::read_to_string(&self.note) {
            Ok(services) => services,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e),
        };
        if is_set()? {
            let output = run("bcdedit.exe", &["/deletevalue", "{current}", "safeboot"])?;
            if !output.status.success() {
                return Err(failure("bcdedit", &output));
            }
        }
        if !in_safe_mode() {
            for service in services.lines().filter(|s| !s.is_empty()) {
                // One that is not there is as good.
                let _ = LOCAL_MACHINE.remove_tree(format!(r"{STARTS_THERE}\{service}"));
            }
            fs::remove_file(&self.note)?;
        }
        Ok(true)
    }
}

/// Whether the next start is to be one in safe mode.
pub fn is_set() -> io::Result<bool> {
    let output = run("bcdedit.exe", &["/enum", "{current}"])?;
    if !output.status.success() {
        return Err(failure("bcdedit", &output));
    }
    // Its names of values are the same in every language.
    let text = String::from_utf8_lossy(&output.stdout);
    Ok(text.lines().any(|l| l.starts_with("safeboot ")))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::print_stderr)]

    use super::*;

    #[test]
    fn without_a_note_nothing_is_touched() {
        let directory = tempfile::tempdir().unwrap();
        assert!(!SafeMode::new(directory.path()).clear().unwrap());
        assert!(!in_safe_mode());
    }

    /// It changes how the computer starts, for a moment, so it only does
    /// anything on CI's runners.
    #[test]
    fn safe_mode_is_set_and_taken_back() {
        if std::env::var_os("OUTPOST_TEST_SAFE_MODE").is_none() {
            eprintln!("skipped: OUTPOST_TEST_SAFE_MODE is not set");
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let service = Service {
            windows_name: "OutpostTest",
            ..crate::REMOTE_AGENT
        };
        let starts = || {
            LOCAL_MACHINE
                .open(format!(r"{STARTS_THERE}\OutpostTest"))
                .and_then(|key| key.get_string(""))
                .ok()
        };
        let safe_mode = SafeMode::new(directory.path());
        assert!(!is_set().unwrap());
        safe_mode.set(&[service]).unwrap();
        assert!(is_set().unwrap());
        assert_eq!(starts().as_deref(), Some("Service"));
        // As the agent does after the start.
        assert!(SafeMode::new(directory.path()).clear().unwrap());
        assert!(!is_set().unwrap());
        assert_eq!(starts(), None);
        assert!(!safe_mode.clear().unwrap());
    }
}
