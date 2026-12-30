// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Starting a program that goes on when this service is stopped, and even
//! when it is removed.

use std::{
    io,
    path::Path,
    process::{Command, Stdio},
};

/// Starts it with nobody watching: its output goes nowhere.
pub fn start(program: &Path, arguments: &[&str]) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    if crate::contained::has_units() {
        return in_unit(program, arguments);
    }
    let mut command = Command::new(program);
    command
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        const NO_WINDOW: u32 = 0x0800_0000;
        const NEW_GROUP: u32 = 0x0000_0200;
        // A directory that somebody works in cannot be deleted.
        let system = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        command
            .current_dir(system)
            .creation_flags(NO_WINDOW | NEW_GROUP);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;

        // launchd ends a service's process group with it.
        command.current_dir("/").process_group(0);
    }
    command.spawn().map(drop)
}

/// In a unit of its own: systemd ends everything in a service's.
#[cfg(target_os = "linux")]
fn in_unit(program: &Path, arguments: &[&str]) -> io::Result<()> {
    let out = Command::new("systemd-run")
        .args(["--quiet", "--collect", "--description=Outpost uninstaller"])
        .arg("--")
        .arg(program)
        .args(arguments)
        .stdin(Stdio::null())
        .output()?;
    if out.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&out.stderr).trim().to_owned();
    Err(io::Error::other(format!("systemd-run: {said}")))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn a_program_is_started_or_the_reason_is_said() {
        let dir = tempfile::tempdir().unwrap();
        assert!(start(&dir.path().join("none"), &[]).is_err());

        let made = dir.path().join("made");
        #[cfg(windows)]
        let (shell, script) = (
            r"C:\Windows\System32\cmd.exe",
            format!("mkdir {}", made.display()),
        );
        #[cfg(windows)]
        let first = "/c";
        #[cfg(unix)]
        let (shell, script, first) = ("/bin/sh", format!("mkdir '{}'", made.display()), "-c");
        start(Path::new(shell), &[first, &script]).unwrap();
        let began = Instant::now();
        while !made.exists() {
            assert!(began.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
