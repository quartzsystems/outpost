// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Where an agent's log goes: on Linux the journal, elsewhere a file that
//! does not grow without end.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::PathBuf,
    sync::{Arc, Mutex},
};

use service::Places;
use tracing::Level;

/// A log file longer than this is set aside, in place of the one before.
const LONGEST: u64 = 5 * 1024 * 1024;

/// `OUTPOST_LOG=debug` says more, to find a fault; see docs/INSTALL.md. More
/// than that is not to be had: libraries would write down what they carry.
fn level() -> Level {
    match std::env::var("OUTPOST_LOG") {
        Ok(wanted) if wanted.trim() == "debug" => Level::DEBUG,
        _ => Level::INFO,
    }
}

/// A worker's: its supervisor takes it from there.
pub fn to_stderr() {
    let subscriber = tracing_subscriber::fmt()
        .with_writer(io::stderr)
        .with_ansi(false)
        .with_max_level(level());
    // The journal has times of its own.
    let _ = if cfg!(target_os = "linux") {
        tracing::subscriber::set_global_default(subscriber.without_time().finish())
    } else {
        tracing::subscriber::set_global_default(subscriber.finish())
    };
}

/// A supervisor's log. Clones write to the same place.
#[derive(Clone)]
pub struct Log(Option<Arc<Mutex<Rotating>>>);

struct Rotating {
    path: PathBuf,
    file: Option<File>,
    length: u64,
}

impl Log {
    pub fn open(places: &Places, program: &str) -> Self {
        if cfg!(target_os = "linux") {
            return Self(None);
        }
        Self::in_file(places.state.join(format!("{program}.log")))
    }

    pub fn in_file(path: PathBuf) -> Self {
        Self(Some(Arc::new(Mutex::new(Rotating {
            path,
            file: None,
            length: 0,
        }))))
    }

    /// Sends this process's own messages here too.
    pub fn receive_ours(&self) {
        if self.0.is_none() {
            return to_stderr();
        }
        let log = self.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(move || log.clone())
            .with_ansi(false)
            .with_max_level(level())
            .finish();
        let _ = tracing::subscriber::set_global_default(subscriber);
    }
}

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match &self.0 {
            None => io::stderr().write(bytes),
            // An agent goes on without its log if the disk is full.
            Some(file) => {
                let _ = file.lock().unwrap_or_else(|p| p.into_inner()).add(bytes);
                Ok(bytes.len())
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Rotating {
    fn add(&mut self, bytes: &[u8]) -> io::Result<()> {
        if self.file.is_some() && self.length + bytes.len() as u64 > LONGEST {
            self.file = None;
            let mut before = self.path.clone().into_os_string();
            before.push(".1");
            fs::rename(&self.path, before)?;
        }
        let file = match &mut self.file {
            Some(file) => file,
            None => {
                let file = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&self.path)?;
                self.length = file.metadata()?.len();
                self.file.insert(file)
            }
        };
        file.write_all(bytes)?;
        self.length += bytes.len() as u64;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn a_log_file_is_set_aside_before_it_is_too_long() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent.log");
        let part = vec![b'x'; 1024 * 1024];
        for _ in 0..2 {
            // Continued where the last process left it.
            let mut log = Log::in_file(path.clone());
            for _ in 0..4 {
                log.write_all(&part).unwrap();
            }
        }
        let size = |p: PathBuf| fs::metadata(p).unwrap().len();
        assert_eq!(size(dir.path().join("agent.log.1")), LONGEST);
        assert_eq!(size(path), 3 * 1024 * 1024);
    }
}
