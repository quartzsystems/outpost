// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

use std::{
    fs, io,
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
};

use tokio::net::{UnixListener, UnixStream};

pub type Stream = UnixStream;

pub struct Door {
    listener: UnixListener,
    path: PathBuf,
}

/// In a directory that only this person gets into.
fn place() -> io::Result<PathBuf> {
    let none = || io::Error::new(io::ErrorKind::NotFound, "no directory of the person's own");
    let directory = if cfg!(target_os = "macos") {
        let home = std::env::var_os("HOME").ok_or_else(none)?;
        Path::new(&home).join("Library/Caches")
    } else {
        std::env::var_os("XDG_RUNTIME_DIR").ok_or_else(none)?.into()
    };
    if !directory.is_absolute() {
        return Err(none());
    }
    Ok(directory.join("outpost-session.sock"))
}

pub async fn connect() -> io::Result<Stream> {
    connect_at(&place()?).await
}

pub async fn connect_at(path: &Path) -> io::Result<Stream> {
    UnixStream::connect(path).await
}

impl Door {
    /// In this process's session. Takes the place of one that was left.
    pub fn open() -> io::Result<Self> {
        Self::open_at(&place()?)
    }

    pub fn open_at(path: &Path) -> io::Result<Self> {
        match fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let listener = UnixListener::bind(path)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        Ok(Self {
            listener,
            path: path.to_owned(),
        })
    }

    pub async fn accept(&mut self) -> io::Result<Stream> {
        Ok(self.listener.accept().await?.0)
    }
}

impl Drop for Door {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}
