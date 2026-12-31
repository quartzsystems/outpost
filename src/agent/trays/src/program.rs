// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The program itself. `outpost-agent` has it inside, so that one signature and
//! one update are for both, and puts it beside itself.

use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

const NAME: &str = "outpost-tray";

fn with(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

/// The one to start: `inside`, once it is in its place, or after `cargo build`
/// the one that lies there already.
pub fn program(inside: Option<&[u8]>) -> io::Result<PathBuf> {
    let name = format!("{NAME}{}", env::consts::EXE_SUFFIX);
    let path = env::current_exe()?.with_file_name(name);
    match inside {
        Some(bytes) => put(&path, bytes)?,
        None if path.is_file() => {}
        None => {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "this agent was built without outpost-tray",
            ));
        }
    }
    Ok(path)
}

/// Everybody may run it, and only the system write it.
fn put(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if fs::read(path).is_ok_and(|there| there == bytes) {
        return Ok(());
    }
    let (new, old) = (with(path, ".new"), with(path, ".old"));
    fs::write(&new, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&new, fs::Permissions::from_mode(0o755))?;
    }
    let _ = fs::remove_file(&old);
    if fs::rename(&new, path).is_err() {
        // Windows replaces no program that runs, but renames it.
        fs::rename(path, &old)?;
        fs::rename(&new, path)?;
        let _ = fs::remove_file(&old);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn it_is_put_there_once_and_replaced_by_another() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("program");
        put(&path, b"one").unwrap();
        let written = fs::metadata(&path).unwrap().modified().unwrap();
        put(&path, b"one").unwrap();
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), written);
        put(&path, b"two").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"two");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
