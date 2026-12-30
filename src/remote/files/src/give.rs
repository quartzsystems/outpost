// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Reading files, one after the other, in an order that is the same each time.

use std::{
    collections::HashSet,
    fs::{self, File, Metadata},
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

use session::bulk::{Behind, Item, Turn};
use sha2::{Digest, Sha256};
use wire::remote::{AllSent, FileBegin, FileEnd, FilePiece, GoOnFrom};

use crate::{Progress, Tell, Told, ns, shown, trouble};

/// Read at once.
const CHUNK: usize = 256 * 1024;

/// What to send.
pub struct Give {
    pub transfer: u64,
    /// Files and folders, each by its whole path.
    pub sources: Vec<PathBuf>,
    /// Where to go on; `None`: from the beginning.
    pub from: Option<GoOnFrom>,
    pub progress: Arc<Progress>,
}

/// Files whose outcome is known while they are still being sent.
type Known = Arc<Mutex<HashSet<u64>>>;

/// Sends until it is dropped or all is sent.
pub struct Giver {
    transfer: u64,
    turn: Turn,
    behind: Arc<Behind>,
    known: Known,
    ended: Arc<AtomicBool>,
}

impl Giver {
    /// Begins. `tell` only hears [`Told::Ended`], and only if it cannot go on.
    pub fn start(give: Give, behind: Arc<Behind>, tell: Tell) -> Self {
        let (known, ended) = (Known::default(), Arc::new(AtomicBool::new(false)));
        let transfer = give.transfer;
        // It counts from the beginning again.
        give.progress.bytes.store(0, Ordering::Relaxed);
        let turn = behind.begin(transfer);
        {
            let (sources, progress, ended) =
                (give.sources.clone(), give.progress.clone(), ended.clone());
            thread::spawn(move || count(&sources, &progress, &ended));
        }
        let work = Work {
            give,
            turn,
            behind: behind.clone(),
            known: known.clone(),
            ended: ended.clone(),
            next: 0,
        };
        thread::spawn(move || {
            if let Err(Stop::Trouble(why)) = work.run() {
                tell(Told::Ended(Some(why)));
            }
        });
        Self {
            transfer,
            turn,
            behind,
            known,
            ended,
        }
    }

    /// The other side has said what became of this file: no more of it is
    /// needed.
    pub fn outcome(&self, index: u64) {
        lock(&self.known).insert(index);
    }
}

fn lock(known: &Known) -> MutexGuard<'_, HashSet<u64>> {
    known.lock().unwrap_or_else(|p| p.into_inner())
}

impl Drop for Giver {
    fn drop(&mut self) {
        self.ended.store(true, Ordering::Relaxed);
        self.behind.forget(self.transfer, self.turn);
    }
}

enum Stop {
    /// Nobody wants it any more.
    Ended,
    Trouble(String),
}

struct Work {
    give: Give,
    turn: Turn,
    behind: Arc<Behind>,
    known: Known,
    ended: Arc<AtomicBool>,
    /// The number of the next file or folder.
    next: u64,
}

/// The entries of a folder by their names.
fn entries(folder: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut all: Vec<PathBuf> = fs::read_dir(folder)?
        .map(|e| e.map(|e| e.path()))
        .collect::<Result<_, _>>()?;
    all.sort();
    Ok(all)
}

/// Whether a folder is one of its own and not a way to another, on which one
/// could go in circles.
fn is_own_folder(path: &Path, about: &Metadata) -> bool {
    about.is_dir() && !fs::symlink_metadata(path).is_ok_and(|m| m.is_symlink())
}

/// How much there is, which is found out while files are sent already.
fn count(sources: &[PathBuf], progress: &Progress, ended: &AtomicBool) {
    let (mut files, mut bytes) = (0, 0);
    let mut left = sources.to_vec();
    while let Some(path) = left.pop() {
        if ended.load(Ordering::Relaxed) {
            return;
        }
        let Ok(about) = fs::metadata(&path) else {
            files += 1;
            continue;
        };
        if about.is_dir() {
            if is_own_folder(&path, &about) {
                left.extend(entries(&path).unwrap_or_default());
            }
        } else {
            files += 1;
            bytes += about.len();
        }
    }
    progress.all_bytes.store(bytes, Ordering::Relaxed);
    progress.all_files.store(files, Ordering::Relaxed);
}

/// What a source is called where it arrives. A drive has no name but its
/// letter.
fn name(path: &Path) -> String {
    match path.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => {
            let letters = shown(path);
            let letters = letters.chars().filter(|c| c.is_ascii_alphanumeric());
            format!("Drive {}", letters.collect::<String>())
        }
    }
}

impl Work {
    fn run(mut self) -> Result<(), Stop> {
        for source in self.give.sources.clone() {
            let source = crate::whole(&source).unwrap_or(source);
            self.entry(&source, name(&source))?;
        }
        // All that is left to say may be that this was all.
        if self.give.from.take().is_some_and(|f| f.index != self.next) {
            return Err(Stop::Trouble(
                "what was being sent is not there any more".into(),
            ));
        }
        self.say(Item::AllSent(AllSent {
            transfer: self.give.transfer,
            count: self.next,
        }))
    }

    fn say(&self, item: Item) -> Result<(), Stop> {
        if self.behind.send_file(self.turn, item) {
            Ok(())
        } else {
            Err(Stop::Ended)
        }
    }

    /// Sends a file, or a folder and all that is in it.
    fn entry(&mut self, path: &Path, to: String) -> Result<(), Stop> {
        if self.ended.load(Ordering::Relaxed) {
            return Err(Stop::Ended);
        }
        let index = self.next;
        self.next += 1;
        // Those before were sent before.
        let mut offset = 0;
        let about = fs::metadata(path);
        let modified = about.as_ref().map_or(0, |a| ns(a.modified()));
        let size = about
            .as_ref()
            .map_or(0, |a| if a.is_dir() { 0 } else { a.len() });
        let skipped = match self.give.from.clone() {
            Some(from) if from.index > index => true,
            Some(from) => {
                if !from.path.is_empty() && from.path != to {
                    return Err(Stop::Trouble(
                        "what is in the folder has changed since it was begun".into(),
                    ));
                }
                if (from.size, from.modified_ns) == (size, modified) {
                    offset = from.offset;
                }
                self.give.from = None;
                false
            }
            None => false,
        };
        let is_folder = about.as_ref().is_ok_and(Metadata::is_dir);
        if !skipped {
            let progress = &self.give.progress;
            self.say(Item::Begin(FileBegin {
                transfer: self.give.transfer,
                index,
                path: to.clone(),
                folder: is_folder,
                size,
                modified_ns: modified,
                offset,
                all_files: progress.all_files.load(Ordering::Relaxed),
                all_bytes: progress.all_bytes.load(Ordering::Relaxed),
                source: shown(path),
            }))?;
        }
        if is_folder {
            let own = about.is_ok_and(|a| is_own_folder(path, &a));
            let inside = if own { entries(path) } else { Ok(Vec::new()) };
            let (inside, why) = match inside {
                Ok(inside) => (inside, String::new()),
                Err(e) => (Vec::new(), trouble(&e)),
            };
            if !skipped {
                self.end(index, None, why)?;
            }
            for path in inside {
                // One whose name is no text could not be named at the other
                // side; it is said so there.
                let below = format!("{to}/{}", name(&path));
                self.entry(&path, below)?;
            }
            return Ok(());
        }
        if skipped {
            self.passed(size);
            return Ok(());
        }
        let read = about.and_then(|_| File::open(path));
        match read {
            Ok(file) => self.file(index, file, size, offset),
            Err(e) => {
                self.passed(size);
                self.end(index, None, trouble(&e))
            }
        }
    }

    /// So much more is done with.
    fn passed(&self, bytes: u64) {
        let progress = &self.give.progress;
        progress.bytes.fetch_add(bytes, Ordering::Relaxed);
    }

    fn end(&self, index: u64, hash: Option<Vec<u8>>, trouble: String) -> Result<(), Stop> {
        self.say(Item::End(FileEnd {
            transfer: self.give.transfer,
            index,
            sha256: hash.unwrap_or_default(),
            trouble,
        }))
    }

    fn file(&self, index: u64, mut file: File, size: u64, offset: u64) -> Result<(), Stop> {
        let mut hashing = Sha256::new();
        let mut buffer = vec![0; CHUNK];
        let mut at = 0;
        // What is there already counts for the hash only.
        while at < size {
            if self.ended.load(Ordering::Relaxed) {
                return Err(Stop::Ended);
            }
            if lock(&self.known).contains(&index) {
                self.passed(size - at);
                return self.end(index, None, "it is not needed".into());
            }
            let until = if at < offset { offset } else { size };
            let most = usize::try_from(until - at).unwrap_or(CHUNK).min(CHUNK);
            let read = match file.read(&mut buffer[..most]) {
                Ok(0) => {
                    self.passed(size - at);
                    let why = "it became shorter while it was read".into();
                    return self.end(index, None, why);
                }
                Ok(read) => read,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    self.passed(size - at);
                    return self.end(index, None, trouble(&e));
                }
            };
            hashing.update(&buffer[..read]);
            if at >= offset {
                self.say(Item::Piece(FilePiece {
                    transfer: self.give.transfer,
                    index,
                    offset: at,
                    data: buffer[..read].to_vec().into(),
                }))?;
            }
            at += read as u64;
            self.passed(read as u64);
        }
        self.end(index, Some(hashing.finalize().to_vec()), String::new())
    }
}
