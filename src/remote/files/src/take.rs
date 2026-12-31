// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Writing files as they come: each beside its place first, and in its place
//! once it is whole.

use std::{
    collections::{BTreeMap, VecDeque},
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::Ordering,
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use session::bulk::{Item, Receipt};
use sha2::{Digest, Sha256};
use wire::{
    SILENCE_LIMIT,
    remote::{
        Existing, FileBegin, FileEnd, FileExists, FileOutcome, FilePiece, GoOnFrom,
        file_outcome::Outcome,
    },
};

use crate::{
    Progress, Tell, Told, at, below,
    notes::{self, Note},
    ns, owner, shown, trouble,
};

/// What was said longer ago than this before the connection was lost has
/// arrived: with less the connection would have been given up before.
const HEARD_AFTER: Duration = Duration::from_secs(2 * SILENCE_LIMIT.as_secs());

/// What to write, and where.
pub struct Take {
    pub transfer: u64,
    /// The folder to write into, which is there.
    pub folder: PathBuf,
    /// The directory for the notes, and the session that is written into them.
    pub notes: PathBuf,
    pub session: String,
    /// It was begun by a process that has ended. The other side has heard of
    /// every file before this one.
    pub again_from: Option<u64>,
    pub progress: Arc<Progress>,
}

/// What a taker is told.
pub enum Order {
    /// What a giver sent. The receipt is given back once it is dealt with.
    Item(Item, Receipt),
    /// What to do with the file that is in the way of this one, and with all.
    Decide(u64, Existing, bool),
    /// The two are joined anew: the giver has to know from where.
    Again,
    /// Give up.
    Stop,
    /// End, but leave what is there in part for another process to go on with.
    Leave,
}

/// Writes until all is there or it is dropped, which removes what is there in
/// part before it returns.
pub struct Taker {
    orders: Sender<Order>,
    thread: Option<JoinHandle<()>>,
}

impl Taker {
    /// Begins. An error is for people.
    pub fn start(take: Take, tell: Tell) -> Result<Self, String> {
        let root = crate::whole(&take.folder).map_err(|e| trouble(&e))?;
        if !root.is_dir() {
            return Err("it is no folder".into());
        }
        let mut note = Note::open(&take.notes, &take.session, take.transfer)
            .map_err(|e| format!("it cannot be noted: {e}"))?;
        let (orders, told) = mpsc::channel();
        let expected = take.again_from.unwrap_or(0);
        let work = Work {
            again: take.again_from.is_some(),
            transfer: take.transfer,
            root,
            progress: take.progress,
            tell,
            expected,
            coming: None,
            held: BTreeMap::new(),
            for_all: None,
            folders: Vec::new(),
            said: VecDeque::new(),
            count: None,
            noted: note.file.take(),
            written: 0,
            tried_again: None,
        };
        let thread = thread::spawn(move || work.run(note, &told));
        Ok(Self {
            orders,
            thread: Some(thread),
        })
    }

    pub fn tell(&self, order: Order) {
        // One that has ended has nothing to do.
        let _ = self.orders.send(order);
    }
}

impl Drop for Taker {
    fn drop(&mut self) {
        let _ = self.orders.send(Order::Stop);
        let itself = |t: &JoinHandle<()>| t.thread().id() == thread::current().id();
        // It may be the last thing it does itself.
        if let Some(thread) = self.thread.take().filter(|t| !itself(t)) {
            let _ = thread.join();
        }
    }
}

/// The file that is being written.
struct Coming {
    begin: FileBegin,
    /// Where it is to be.
    place: PathBuf,
    part: PathBuf,
    /// `None` once nothing more of it is wanted.
    file: Option<File>,
    hashing: Sha256,
    written: u64,
    /// Why it cannot be written.
    trouble: Option<String>,
    /// What to do about the file that is in its way, once that is decided.
    decided: Option<Existing>,
    /// Somebody was asked about that.
    asked: bool,
}

/// One that is whole, and waits for somebody to decide.
struct Held {
    begin: FileBegin,
    place: PathBuf,
    part: PathBuf,
    hash: Vec<u8>,
}

struct Work {
    transfer: u64,
    root: PathBuf,
    progress: Arc<Progress>,
    tell: Tell,
    /// Another process began it.
    again: bool,
    /// The number of the next file.
    expected: u64,
    coming: Option<Coming>,
    held: BTreeMap<u64, Held>,
    for_all: Option<Existing>,
    /// Folders that were made or written into, and what their time is to be.
    folders: Vec<(PathBuf, i64)>,
    /// What was said of late, in case it did not arrive.
    said: VecDeque<(Instant, FileOutcome)>,
    /// How many files and folders there are, once all are sent.
    count: Option<u64>,
    /// The large file at which a process that has ended was.
    noted: Option<FileBegin>,
    /// How much of the file whose outcome is said next was written.
    written: u64,
    /// This file was wrong when it was whole, and is sent once more.
    tried_again: Option<u64>,
}

impl Work {
    fn run(mut self, mut note: Note, told: &Receiver<Order>) {
        let ended = loop {
            let order = told.recv().unwrap_or(Order::Stop);
            match order {
                Order::Item(item, _receipt) => match item {
                    Item::Begin(begin) => self.begin(begin, &mut note),
                    Item::Piece(piece) => self.piece(&piece),
                    Item::End(end) => self.end(&end),
                    Item::AllSent(all) => self.count = Some(all.count),
                    Item::Clipboard(_) | Item::Blob(_) | Item::Folder(_) => {}
                },
                Order::Decide(index, existing, all) => self.decide(index, existing, all),
                Order::Again => self.again(),
                Order::Stop => break None,
                Order::Leave => {
                    if let Some(Coming { file: Some(f), .. }) = &self.coming {
                        let _ = f.sync_all();
                    }
                    return;
                }
            }
            if self.count.is_some_and(|c| c <= self.expected)
                && self.held.is_empty()
                && self.coming.is_none()
            {
                break Some(());
            }
        };
        if ended.is_some() {
            // Writing into them has changed their times.
            for (folder, modified) in self.folders.iter().rev() {
                set_time(folder, *modified);
            }
        }
        // Files are closed before they are removed.
        self.coming = None;
        note.clear(self.transfer);
        if ended.is_some() {
            (self.tell)(Told::Ended(None));
        }
    }

    fn say(&mut self, outcome: FileOutcome) {
        self.progress.count(&outcome);
        self.said.push_back((Instant::now(), outcome.clone()));
        while self
            .said
            .pop_front_if(|(at, _)| at.elapsed() > HEARD_AFTER)
            .is_some()
        {}
        (self.tell)(Told::Outcome(outcome));
    }

    fn outcome(&mut self, begin: &FileBegin, hash: Vec<u8>, done: Result<Option<PathBuf>, String>) {
        // What did not come any more counts as if it had.
        let left = begin.size.saturating_sub(std::mem::take(&mut self.written));
        self.progress.bytes.fetch_add(left, Ordering::Relaxed);
        let (outcome, path, trouble) = match done {
            Ok(Some(path)) => (Outcome::Stored, shown(&path), String::new()),
            Ok(None) => (Outcome::Skipped, String::new(), String::new()),
            Err(why) => (Outcome::Failed, String::new(), why),
        };
        self.say(FileOutcome {
            transfer: self.transfer,
            index: begin.index,
            outcome: outcome.into(),
            path,
            trouble,
            source: begin.source.clone(),
            size: begin.size,
            sha256: hash,
            folder: begin.folder,
        });
    }

    fn begin(&mut self, begin: FileBegin, note: &mut Note) {
        if begin.all_files > 0 {
            self.progress
                .all_files
                .store(begin.all_files, Ordering::Relaxed);
            self.progress
                .all_bytes
                .store(begin.all_bytes, Ordering::Relaxed);
        }
        if begin.index != self.expected {
            // From before the connection was lost.
            return;
        }
        // Going on with what is there, or from its beginning.
        let before = self.coming.take().filter(|c| {
            c.trouble.is_none()
                && begin.offset > 0
                && c.written == begin.offset
                && c.begin.path == begin.path
        });
        if let Some(mut before) = before {
            before.begin = begin;
            self.coming = Some(before);
            return;
        }
        let (place, part) = match self.places(&begin, note) {
            Ok(places) => places,
            Err(why) => return self.coming = Some(Coming::failed(begin, why)),
        };
        if begin.folder {
            let made = self.folder(&place, begin.modified_ns);
            let mut coming = Coming::failed(begin, String::new());
            coming.trouble = made.err();
            coming.place = place;
            self.coming = Some(coming);
            return;
        }
        let mut coming = Coming {
            decided: self.for_all,
            begin,
            place,
            part,
            file: None,
            hashing: Sha256::new(),
            written: 0,
            trouble: None,
            asked: false,
        };
        match coming.open() {
            Ok(()) => {}
            Err(e) => coming.trouble = Some(trouble(&e)),
        }
        // What an earlier process wrote of it.
        self.progress
            .bytes
            .fetch_add(coming.written, Ordering::Relaxed);
        self.in_the_way(&mut coming);
        self.coming = Some(coming);
    }

    /// Where a file is to be, and where until it is whole.
    fn places(&mut self, begin: &FileBegin, note: &mut Note) -> Result<(PathBuf, PathBuf), String> {
        let place = below(&self.root, &begin.path).ok_or("its name cannot be used here")?;
        let folder = place.parent().unwrap_or(&self.root).to_owned();
        if !begin.folder {
            if folder != self.root {
                self.is_ours(&folder)?;
            }
            note.folder(&folder)
                .and_then(|()| note.large(begin))
                .map_err(|e| format!("it cannot be noted: {e}"))?;
        }
        let part = folder.join(notes::part(self.transfer, begin.index));
        Ok((place, part))
    }

    /// Nothing is written by way of a link that somebody else has put there.
    fn is_ours(&self, folder: &Path) -> Result<(), String> {
        let mut at = Some(folder);
        while let Some(path) = at.filter(|p| *p != self.root) {
            let about = fs::symlink_metadata(path).map_err(|e| trouble(&e))?;
            if !about.is_dir() || about.is_symlink() {
                return Err("its folder is a link to another place".into());
            }
            at = path.parent();
        }
        Ok(())
    }

    fn folder(&mut self, place: &Path, modified: i64) -> Result<(), String> {
        if let Some(parent) = place.parent().filter(|p| *p != self.root) {
            self.is_ours(parent)?;
        }
        match fs::create_dir(place) {
            Ok(()) => {
                owner::give_folder(place).map_err(|e| trouble(&e))?;
                self.folders.push((place.to_owned(), modified));
                Ok(())
            }
            // It stays as it is, but for what is put into it.
            Err(_) if place.is_dir() => self.is_ours(place),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                Err("there is a file of that name".into())
            }
            Err(e) => Err(trouble(&e)),
        }
    }

    /// Whether a file is in the way: asks what to do about it, while this one
    /// comes already, unless it is known.
    fn in_the_way(&mut self, coming: &mut Coming) {
        if coming.trouble.is_some() || coming.decided == Some(Existing::Replace) {
            return;
        }
        let Ok(about) = fs::metadata(&coming.place) else {
            return;
        };
        if about.is_dir() {
            coming.give_up("there is a folder of that name".into());
            return;
        }
        match coming.decided {
            Some(Existing::Skip) => self.skip(coming),
            Some(_) => {}
            None if self.again && self.is_the_same(coming, &about) => {
                coming.decided = Some(Existing::Replace);
            }
            None => self.ask(&coming.begin, &coming.place, &about),
        }
        coming.asked = coming.decided.is_none();
    }

    /// Whether this one was stored just before the process that did it ended:
    /// putting it there again changes nothing.
    fn is_the_same(&self, coming: &Coming, about: &fs::Metadata) -> bool {
        about.len() == coming.begin.size
            && coming.begin.modified_ns != 0
            && ns(about.modified()) / 1000 == coming.begin.modified_ns / 1000
    }

    fn ask(&self, begin: &FileBegin, place: &Path, there: &fs::Metadata) {
        (self.tell)(Told::Exists(FileExists {
            transfer: self.transfer,
            index: begin.index,
            path: shown(place),
            size: there.len(),
            modified_ns: ns(there.modified()),
            new_size: begin.size,
            new_modified_ns: begin.modified_ns,
        }));
    }

    /// Nothing more of it is needed, which the giver is told at once.
    fn skip(&mut self, coming: &mut Coming) {
        coming.file = None;
        let _ = fs::remove_file(&coming.part);
        coming.decided = Some(Existing::Skip);
        self.written = coming.written;
        self.outcome(&coming.begin, Vec::new(), Ok(None));
    }

    fn piece(&mut self, piece: &FilePiece) {
        let Some(coming) = self
            .coming
            .as_mut()
            .filter(|c| c.begin.index == piece.index)
        else {
            return;
        };
        let Some(file) = &mut coming.file else {
            return;
        };
        if piece.offset != coming.written
            || coming.written + piece.data.len() as u64 > coming.begin.size
        {
            return coming.give_up("its pieces do not fit together".into());
        }
        if let Err(e) = file.write_all(&piece.data) {
            return coming.give_up(trouble(&e));
        }
        coming.hashing.update(&piece.data);
        let bytes = piece.data.len() as u64;
        coming.written += bytes;
        self.progress.bytes.fetch_add(bytes, Ordering::Relaxed);
    }

    fn end(&mut self, end: &FileEnd) {
        let Some(mut coming) = self.coming.take_if(|c| c.begin.index == end.index) else {
            return;
        };
        self.expected = end.index + 1;
        self.written = coming.written;
        if coming.decided == Some(Existing::Skip) && coming.file.is_none() {
            // That was said already.
            return;
        }
        if coming.trouble.is_none() && !end.trouble.is_empty() {
            coming.give_up(end.trouble.clone());
        }
        if coming.begin.folder {
            let done = match coming.trouble.take() {
                Some(why) => Err(why),
                None => Ok(Some(coming.place.clone())),
            };
            return self.outcome(&coming.begin, Vec::new(), done);
        }
        if let Some(why) = coming.trouble.take() {
            let _ = fs::remove_file(&coming.part);
            return self.outcome(&coming.begin, Vec::new(), Err(why));
        }
        let hash = std::mem::take(&mut coming.hashing).finalize().to_vec();
        if coming.written != coming.begin.size || hash != end.sha256 {
            coming.file = None;
            let _ = fs::remove_file(&coming.part);
            // What an earlier process left may not have reached the disk.
            if self.again && self.tried_again != Some(end.index) {
                self.tried_again = Some(end.index);
                self.expected = end.index;
                return (self.tell)(Told::GoOnFrom(go_on(self.transfer, &coming.begin, 0)));
            }
            let why = "what arrived is not what was sent".to_owned();
            return self.outcome(&coming.begin, Vec::new(), Err(why));
        }
        if let Some(file) = coming.file.take() {
            if let Some(modified) = at(coming.begin.modified_ns) {
                let _ = file.set_modified(modified);
            }
            // Closed: Windows does not rename what is open.
            drop(file);
        }
        let asked = coming.asked;
        let held = Held {
            begin: coming.begin,
            place: coming.place,
            part: coming.part,
            hash,
        };
        self.settle(held, coming.decided, asked);
    }

    /// Puts a whole file in its place, or keeps it until it is known what to
    /// do about the one that is there.
    fn settle(&mut self, held: Held, decided: Option<Existing>, asked: bool) {
        let Held {
            begin,
            place,
            part,
            hash,
        } = &held;
        let done = match decided {
            Some(Existing::Skip) if place.exists() => Ok(None),
            Some(Existing::Replace) => replace(part, place).map(|()| Some(place.clone())),
            Some(Existing::KeepBoth) => beside(part, place).map(Some),
            _ => match put(part, place) {
                Ok(()) => Ok(Some(place.clone())),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    // It may have come after this one began.
                    if !asked && let Ok(there) = fs::metadata(place) {
                        self.ask(begin, place, &there);
                    }
                    self.held.insert(begin.index, held);
                    return;
                }
                Err(e) => Err(e),
            },
        };
        if !matches!(done, Ok(Some(_))) {
            let _ = fs::remove_file(part);
        }
        let done = done.map_err(|e| trouble(&e));
        let (begin, hash) = (begin.clone(), hash.clone());
        self.outcome(&begin, hash, done);
    }

    fn decide(&mut self, index: u64, existing: Existing, all: bool) {
        if existing == Existing::Unspecified {
            return;
        }
        if all {
            self.for_all = Some(existing);
        }
        if let Some(mut coming) = self
            .coming
            .take_if(|c| (all || c.begin.index == index) && c.decided.is_none())
        {
            coming.decided = Some(existing);
            // One that is in nobody's way is not skipped.
            if existing == Existing::Skip && coming.trouble.is_none() && coming.place.exists() {
                self.skip(&mut coming);
            }
            self.coming = Some(coming);
        }
        let which: Vec<u64> = self.held.keys().copied().collect();
        for i in which.into_iter().filter(|i| all || *i == index) {
            if let Some(held) = self.held.remove(&i) {
                self.settle(held, Some(existing), true);
            }
        }
    }

    /// Says from where to go on, and again what may not have been heard.
    fn again(&mut self) {
        let from = match &mut self.coming {
            Some(c) if c.trouble.is_none() && c.file.is_some() => {
                go_on(self.transfer, &c.begin, c.written)
            }
            Some(c) => go_on(self.transfer, &c.begin, 0),
            None => self.left_over(),
        };
        let said: Vec<_> = self
            .said
            .iter()
            .filter(|(at, _)| at.elapsed() < HEARD_AFTER)
            .map(|(_, outcome)| outcome.clone())
            .collect();
        for outcome in said {
            (self.tell)(Told::OutcomeAgain(outcome));
        }
        // Whoever was asked may not have heard it.
        if let Some(c) = self
            .coming
            .as_ref()
            .filter(|c| c.asked && c.decided.is_none())
            && let Ok(there) = fs::metadata(&c.place)
        {
            self.ask(&c.begin, &c.place, &there);
        }
        for held in self.held.values() {
            if let Ok(there) = fs::metadata(&held.place) {
                self.ask(&held.begin, &held.place, &there);
            }
        }
        self.count = None;
        (self.tell)(Told::GoOnFrom(from));
    }

    /// Where a process that has ended was.
    fn left_over(&mut self) -> GoOnFrom {
        let nothing = GoOnFrom {
            transfer: self.transfer,
            index: self.expected,
            ..GoOnFrom::default()
        };
        let Some(begin) = self.noted.take().filter(|b| b.index == self.expected) else {
            return nothing;
        };
        let part = below(&self.root, &begin.path)
            .map(|place| place.with_file_name(notes::part(self.transfer, begin.index)));
        match part.map(fs::metadata) {
            Some(Ok(there)) => go_on(self.transfer, &begin, there.len().min(begin.size)),
            _ => nothing,
        }
    }
}

fn go_on(transfer: u64, begin: &FileBegin, offset: u64) -> GoOnFrom {
    GoOnFrom {
        transfer,
        index: begin.index,
        offset,
        size: begin.size,
        modified_ns: begin.modified_ns,
        path: begin.path.clone(),
    }
}

impl Coming {
    fn failed(begin: FileBegin, why: String) -> Self {
        Self {
            begin,
            place: PathBuf::new(),
            part: PathBuf::new(),
            file: None,
            hashing: Sha256::new(),
            written: 0,
            trouble: Some(why),
            decided: None,
            asked: false,
        }
    }

    fn give_up(&mut self, why: String) {
        self.trouble = Some(why);
        self.file = None;
        let _ = fs::remove_file(&self.part);
    }

    /// Opens the file to write into, with what an earlier process left of it
    /// if the giver goes on from there.
    fn open(&mut self) -> io::Result<()> {
        if self.begin.offset > 0 {
            let mut file = OpenOptions::new().read(true).write(true).open(&self.part)?;
            let mut left = self.begin.offset;
            let mut buffer = vec![0; 256 * 1024];
            while left > 0 {
                let most = usize::try_from(left)
                    .unwrap_or(buffer.len())
                    .min(buffer.len());
                let read = file.read(&mut buffer[..most])?;
                if read == 0 {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                self.hashing.update(&buffer[..read]);
                left -= read as u64;
            }
            file.set_len(self.begin.offset)?;
            self.written = self.begin.offset;
            self.file = Some(file);
            return Ok(());
        }
        // Never through something that somebody else has put there.
        let _ = fs::remove_file(&self.part);
        let file = File::create_new(&self.part)?;
        owner::give(&file, &self.part)?;
        self.file = Some(file);
        Ok(())
    }
}

fn set_time(folder: &Path, modified: i64) {
    let Some(modified) = at(modified) else { return };
    let mut options = OpenOptions::new();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // A folder is opened only this way: FILE_WRITE_ATTRIBUTES, with
        // FILE_FLAG_BACKUP_SEMANTICS.
        options.access_mode(0x100).custom_flags(0x0200_0000);
    }
    #[cfg(not(windows))]
    options.read(true);
    if let Ok(folder) = options.open(folder) {
        let _ = folder.set_modified(modified);
    }
}

/// Puts a file in its place unless there is one.
fn put(part: &Path, place: &Path) -> io::Result<()> {
    // A second name for it is never given over another file, even if that has
    // come this moment. Not every disk can do that.
    match fs::hard_link(part, place) {
        Ok(()) => fs::remove_file(part),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(e),
        Err(_) if fs::symlink_metadata(place).is_ok() => Err(io::ErrorKind::AlreadyExists.into()),
        Err(_) => fs::rename(part, place),
    }
}

#[allow(clippy::permissions_set_readonly_false)]
fn replace(part: &Path, place: &Path) -> io::Result<()> {
    let first = fs::rename(part, place);
    if first.is_ok() {
        return first;
    }
    // Windows does not replace one that is only to be read.
    let Ok(about) = fs::metadata(place) else {
        return first;
    };
    let mut may = about.permissions();
    if !cfg!(windows) || !may.readonly() {
        return first;
    }
    may.set_readonly(false);
    fs::set_permissions(place, may)?;
    fs::rename(part, place)
}

/// Puts a file beside the one in its place, under a name nobody has.
fn beside(part: &Path, place: &Path) -> io::Result<PathBuf> {
    let text = |p: Option<&std::ffi::OsStr>| p.map(|t| t.to_string_lossy().into_owned());
    let stem = text(place.file_stem()).unwrap_or_default();
    let ending = text(place.extension()).map_or(String::new(), |e| format!(".{e}"));
    match put(part, place) {
        Ok(()) => return Ok(place.to_owned()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    for n in 2..100_000 {
        let other = place.with_file_name(format!("{stem} ({n}){ending}"));
        match put(part, &other) {
            Ok(()) => return Ok(other),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}
