// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Directories only administrators can write to, and Windows' list of
//! installed apps.

use std::{fs, io, path::Path};

use service::Places;

use crate::{Doing, Failure};

/// Creates the installation's directories, or makes ones that are there safe
/// to use.
pub fn prepare(places: &Places) -> Result<(), Failure> {
    for dir in places.directories() {
        match fs::symlink_metadata(dir) {
            Ok(m) if !m.is_dir() => {
                return Err(Failure::new(format!(
                    "{} is not a directory",
                    dir.display()
                )));
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                fs::create_dir_all(dir).doing(format!("creating {}", dir.display()))?;
            }
            Err(e) => return Err(e).doing(dir.display()),
        }
        protect(dir, dir == places.programs).doing(format!("protecting {}", dir.display()))?;
    }
    Ok(())
}

#[cfg(unix)]
fn protect(dir: &Path, readable: bool) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    std::os::unix::fs::chown(dir, Some(0), Some(0))?;
    let mode = if readable { 0o755 } else { 0o700 };
    fs::set_permissions(dir, fs::Permissions::from_mode(mode))
}

/// Anybody may create a directory in `C:\ProgramData`, and would own it: it is
/// taken from them, with everything in it.
#[cfg(windows)]
fn protect(dir: &Path, readable: bool) -> io::Result<()> {
    if readable {
        // Inherits what it needs from C:\Program Files.
        return Ok(());
    }
    let icacls = |path: &Path, arguments: &[&str]| {
        let system = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        let out = std::process::Command::new(Path::new(&system).join(r"System32\icacls.exe"))
            .arg(path)
            .args(arguments)
            .arg("/Q")
            .output()?;
        if out.status.success() {
            return Ok(());
        }
        let said = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        Err(io::Error::other(format!("icacls: {said}")))
    };
    // By number, since the names are translated: Administrators and SYSTEM.
    icacls(dir, &["/setowner", "*S-1-5-32-544", "/T"])?;
    // Only what it inherits, then not even that, then these two.
    icacls(dir, &["/reset"])?;
    icacls(
        dir,
        &[
            "/inheritance:r",
            "/grant:r",
            "*S-1-5-18:(OI)(CI)F",
            "*S-1-5-32-544:(OI)(CI)F",
        ],
    )?;
    if fs::read_dir(dir)?.next().is_some() {
        icacls(&dir.join("*"), &["/reset", "/T"])?;
    }
    Ok(())
}

/// Replaces a program that may be running.
pub fn put_program(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut name = path.as_os_str().to_owned();
    name.push(".tmp");
    let beside = Path::new(&name);
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o755);
    let mut file = options.open(beside)?;
    io::Write::write_all(&mut file, bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(beside, path)
}

#[cfg(windows)]
pub use apps::{list, unlist};

/// Settings, Apps, Installed apps.
#[cfg(windows)]
mod apps {
    use service::Places;
    use windows_registry::{LOCAL_MACHINE, Result};

    const PARENT: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
    const NAME: &str = "Outpost";

    pub fn list(places: &Places, kilobytes: u32) -> Result<()> {
        let setup = places.programs.join("outpost-setup.exe");
        let setup = setup.display();
        let key = LOCAL_MACHINE.create(format!(r"{PARENT}\{NAME}"))?;
        for (name, value) in [
            ("DisplayName", "Outpost Agent"),
            ("DisplayVersion", release::VERSION),
            ("Publisher", "Quartz Systems"),
            ("DisplayIcon", &setup.to_string()),
            ("InstallLocation", &places.programs.display().to_string()),
            ("UninstallString", &format!("\"{setup}\" uninstall")),
            (
                "QuietUninstallString",
                &format!("\"{setup}\" uninstall --silent"),
            ),
        ] {
            key.set_string(name, value)?;
        }
        key.set_u32("NoModify", 1)?;
        key.set_u32("NoRepair", 1)?;
        key.set_u32("EstimatedSize", kilobytes)
    }

    pub fn unlist() -> Result<()> {
        let parent = LOCAL_MACHINE.options().read().write().open(PARENT)?;
        if parent.open(NAME).is_err() {
            return Ok(());
        }
        parent.remove_tree(NAME)
    }
}
