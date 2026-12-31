// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The program that helpers are. The agent is static, so that it runs on every
//! Linux, and so it cannot use the libraries of a desktop. It has the same
//! program inside that can, for where those are, and puts it beside itself.

use std::{
    env, fs, io,
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::OnceLock,
};

/// As `ci/agents.sh` builds it; there is none after `cargo build`.
const DESKTOP: Option<&[u8]> = include!(concat!(env!("OUT_DIR"), "/desktop.rs"));
const NAME: &str = "outpost-remote-desktop";

/// The one to start.
pub fn helper() -> io::Result<&'static Path> {
    static PROGRAM: OnceLock<PathBuf> = OnceLock::new();
    if let Some(program) = PROGRAM.get() {
        return Ok(program);
    }
    let own = env::current_exe()?;
    let found = DESKTOP.and_then(|bytes| {
        let path = own.with_file_name(NAME);
        match put(&path, bytes).and_then(|()| runs(&path)) {
            Ok(()) => Some(path),
            Err(error) => {
                // As on systems with another C library: X11 can be shown anyway.
                tracing::warn!(%error, "this device's libraries cannot be used");
                None
            }
        }
    });
    Ok(PROGRAM.get_or_init(|| found.unwrap_or(own)))
}

/// Everybody may run it, and only root write it.
fn put(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if fs::read(path).is_ok_and(|there| there == bytes) {
        return Ok(());
    }
    let new = path.with_extension("new");
    fs::write(&new, bytes)?;
    fs::set_permissions(&new, fs::Permissions::from_mode(0o755))?;
    // One that runs keeps what it has.
    fs::rename(new, path)
}

fn runs(path: &Path) -> io::Result<()> {
    let done = Command::new(path)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status()?;
    if done.success() {
        Ok(())
    } else {
        Err(io::Error::other(done.to_string()))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn it_is_put_there_once_and_has_to_run() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(NAME);
        put(&path, b"#!/bin/sh\nexit 0\n").unwrap();
        runs(&path).unwrap();
        let written = fs::metadata(&path).unwrap().modified().unwrap();
        put(&path, b"#!/bin/sh\nexit 0\n").unwrap();
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), written);
        put(&path, b"#!/bin/sh\nexit 127\n").unwrap();
        assert!(runs(&path).is_err());
        // Nothing else is left.
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
