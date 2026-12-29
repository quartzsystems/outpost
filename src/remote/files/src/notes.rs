// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What is written down about a transfer while it runs: the folders in which
//! something may be there in part, and which large file was the last. Whoever has the note open is at work on it;
//! one that nobody has open was left behind, and so were those files.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
};

use wire::remote::FileBegin;

/// Files from this size on are worth going on with after a restart.
const LARGE: u64 = 4 << 20;

/// The name of a file that is there in part.
pub fn part(transfer: u64, index: u64) -> String {
    format!(".outpost-{transfer:016x}-{index}.part")
}

/// A transfer's note, which this holds open.
pub struct Note {
    path: PathBuf,
    open: File,
    folders: Vec<PathBuf>,
    /// The large file that was begun last, before this was opened.
    pub file: Option<FileBegin>,
}

/// What a note says.
#[derive(Default)]
struct Said {
    session: String,
    folders: Vec<PathBuf>,
    file: Option<FileBegin>,
}

impl Note {
    /// Takes over the note of a transfer of a session, or begins one. An error
    /// if somebody else has it.
    pub fn open(notes: &Path, session: &str, transfer: u64) -> io::Result<Self> {
        fs::create_dir_all(notes)?;
        let path = notes.join(format!("{transfer:016x}"));
        let mut open = OpenOptions::new()
            .read(true)
            .append(true)
            .create(true)
            .open(&path)?;
        open.try_lock()?;
        let said = read(&mut open)?;
        if said.session.is_empty() {
            writeln!(open, "{session}")?;
        } else if said.session != session {
            return Err(io::Error::other("it belongs to another session"));
        }
        Ok(Self {
            path,
            open,
            folders: said.folders,
            file: said.file,
        })
    }

    /// Something in this folder is about to be there in part.
    pub fn folder(&mut self, folder: &Path) -> io::Result<()> {
        if self.folders.iter().any(|f| f == folder) {
            return Ok(());
        }
        // A name that is no text could not be read back.
        let text = folder.to_str().ok_or(io::ErrorKind::InvalidFilename)?;
        writeln!(self.open, "{text}")?;
        self.open.sync_data()?;
        self.folders.push(folder.to_owned());
        Ok(())
    }

    /// This file is about to be written, if it is large.
    pub fn large(&mut self, begin: &FileBegin) -> io::Result<()> {
        if begin.size < LARGE {
            return Ok(());
        }
        let FileBegin {
            index,
            size,
            modified_ns,
            path,
            ..
        } = begin;
        writeln!(self.open, "{FILE}{index} {size} {modified_ns} {path}")?;
        self.open.sync_data()
    }

    /// Removes what is there in part, and the note.
    pub fn clear(self, transfer: u64) {
        clear(&self.folders, transfer);
        drop(self.open);
        let _ = fs::remove_file(&self.path);
    }
}

/// Begins a line about a file. No whole path begins so.
const FILE: char = '>';

fn read(file: &mut File) -> io::Result<Said> {
    let mut text = String::new();
    file.rewind()?;
    file.read_to_string(&mut text)?;
    // A line that was not written to its end is none.
    let whole = text.rfind('\n').map_or("", |end| &text[..end]);
    let mut lines = whole.lines();
    let mut said = Said {
        session: lines.next().unwrap_or_default().to_owned(),
        ..Said::default()
    };
    for line in lines {
        match line.strip_prefix(FILE) {
            Some(line) => said.file = begun(line),
            None => said.folders.push(line.into()),
        }
    }
    Ok(said)
}

fn begun(line: &str) -> Option<FileBegin> {
    let mut parts = line.splitn(4, ' ');
    Some(FileBegin {
        index: parts.next()?.parse().ok()?,
        size: parts.next()?.parse().ok()?,
        modified_ns: parts.next()?.parse().ok()?,
        path: parts.next()?.to_owned(),
        ..FileBegin::default()
    })
}

fn clear(folders: &[PathBuf], transfer: u64) {
    let begins = format!(".outpost-{transfer:016x}-");
    for folder in folders {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let ours = name
                .to_str()
                .is_some_and(|n| n.starts_with(&begins) && n.ends_with(".part"));
            if ours && let Err(e) = fs::remove_file(entry.path()) {
                eprintln!("{} stays: {e}", entry.path().display());
            }
        }
    }
}

/// Removes what transfers left behind whose process has ended, but for those
/// of the session `except`, which may go on.
pub fn sweep(notes: &Path, except: Option<&str>) {
    for entry in fs::read_dir(notes).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let transfer = name.to_str().and_then(|n| u64::from_str_radix(n, 16).ok());
        let Some(transfer) = transfer else { continue };
        let Ok(mut file) = OpenOptions::new().read(true).write(true).open(entry.path()) else {
            continue;
        };
        if file.try_lock().is_err() {
            continue;
        }
        let Ok(said) = read(&mut file) else {
            continue;
        };
        if except.is_some_and(|e| e == said.session) {
            continue;
        }
        clear(&said.folders, transfer);
        drop(file);
        let _ = fs::remove_file(entry.path());
    }
}

/// Whether anything of this session was left behind to go on with, or of any.
pub fn any(notes: &Path) -> bool {
    fs::read_dir(notes).is_ok_and(|mut all| all.next().is_some())
}
