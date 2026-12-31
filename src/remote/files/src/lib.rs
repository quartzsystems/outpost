// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Files on their way from one side of a remote desktop session to the other.
//!
//! Both sides use the same two halves: a [`Giver`] reads files and a [`Taker`]
//! writes them, each on a thread of its own. The giver sends one file after
//! the other without waiting for answers; the taker says what became of each.
//! A file is written beside its place under a name of its own and renamed only
//! once it is whole and hashes to what the other side says. When the
//! connection is lost the giver ends, and the taker stays and knows from where
//! another giver has to go on. A taker that ends removes what is there in part,
//! and leaves a note on the disk for as long as it runs, so that this happens
//! also if the whole process ends ([`notes`]).
//!
//! Nothing here knows of connections: what is to be said goes to a
//! [`Behind`](session::bulk::Behind), or to whoever listens ([`Told`]).

mod folder;
mod give;
pub mod notes;
mod owner;
mod take;
mod transfers;

pub use folder::list;
pub use give::{Give, Giver};
pub use take::{Order, Take, Taker};
pub use transfers::{Tells, Transfers};

use std::{
    path::{Component, Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use wire::remote::{FileExists, FileOutcome, GoOnFrom};

/// What a giver or a taker has to say.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum Told {
    /// To the giver: what became of a file.
    Outcome(FileOutcome),
    /// The same as before, which may not have been heard.
    OutcomeAgain(FileOutcome),
    /// To the giver: where another one has to go on.
    GoOnFrom(GoOnFrom),
    /// Somebody has to decide.
    Exists(FileExists),
    /// It is over, for the last time: why, if not because all is done.
    Ended(Option<String>),
}

pub type Tell = Arc<dyn Fn(Told) + Send + Sync>;

/// How far a transfer is.
#[derive(Debug, Default)]
pub struct Progress {
    pub bytes: AtomicU64,
    /// Files with an outcome, and those of them that did not arrive.
    pub files: AtomicU64,
    pub failed: AtomicU64,
    pub skipped: AtomicU64,
    /// All there are; 0 until that is known.
    pub all_files: AtomicU64,
    pub all_bytes: AtomicU64,
}

impl Progress {
    /// What became of a file, for the counts.
    pub fn count(&self, outcome: &FileOutcome) {
        use wire::remote::file_outcome::Outcome;
        if outcome.folder {
            return;
        }
        self.files.fetch_add(1, Ordering::Relaxed);
        match outcome.outcome() {
            Outcome::Stored => {}
            Outcome::Skipped => {
                self.skipped.fetch_add(1, Ordering::Relaxed);
            }
            _ => {
                self.failed.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

/// In nanoseconds since 1970; 0 if there is none.
fn ns(time: std::io::Result<SystemTime>) -> i64 {
    let since = time.ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok());
    since.map_or(0, |d| i64::try_from(d.as_nanos()).unwrap_or(0))
}

fn at(ns: i64) -> Option<SystemTime> {
    let ns = u64::try_from(ns).ok().filter(|ns| *ns > 0)?;
    UNIX_EPOCH.checked_add(Duration::from_nanos(ns))
}

/// A path as Windows takes it whatever its length and its names, and any other
/// system as well.
fn whole(path: &Path) -> std::io::Result<PathBuf> {
    path.canonicalize()
}

/// The same path for people.
pub fn shown(path: &Path) -> String {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
}

/// A name that stays in the folder it is put into. Nobody is trusted to send
/// only such ones.
fn is_name(name: &str) -> bool {
    let letters = !name.contains(['/', '\\', ':', '\0']) && !name.chars().any(|c| c < ' ');
    let one = matches!(
        Path::new(name).components().collect::<Vec<_>>()[..],
        [Component::Normal(n)] if n == name
    );
    letters && one && name.len() <= 1024
}

/// Below `root`, from its parts between slashes.
fn below(root: &Path, path: &str) -> Option<PathBuf> {
    let mut at = root.to_owned();
    for name in path.split('/') {
        if !is_name(name) {
            return None;
        }
        at.push(name);
    }
    Some(at)
}

/// Why something with a file did not work, for people.
fn trouble(e: &std::io::Error) -> String {
    use std::io::ErrorKind;
    match e.kind() {
        ErrorKind::NotFound => "it is not there any more".into(),
        ErrorKind::PermissionDenied => "access was denied".into(),
        ErrorKind::StorageFull => "the disk is full".into(),
        // Windows: another program has it open.
        _ if cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33)) => {
            "another program is using it".into()
        }
        _ => e.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_leaves_its_folder() {
        let root = Path::new("root");
        assert_eq!(
            below(root, "a/b c/ü.txt"),
            Some(root.join("a").join("b c").join("ü.txt"))
        );
        for bad in [
            "", "/a", "a/", "a//b", "..", "a/../b", ".", "a/.", "a\\b", "c:", "a:stream", "a\0",
            "a\n",
        ] {
            assert_eq!(below(root, bad), None, "{bad:?}");
        }
    }

    #[test]
    fn paths_are_shown_as_people_know_them() {
        assert_eq!(shown(Path::new(r"\\?\C:\a")), r"C:\a");
        assert_eq!(shown(Path::new(r"\\?\UNC\server\share")), r"\\server\share");
        assert_eq!(shown(Path::new("/home/a")), "/home/a");
    }
}
