// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The files of a session as the viewer shows them: its transfers, the browser
//! for the device's folders, and what somebody has to decide.

use std::{
    collections::{BTreeSet, VecDeque},
    path::PathBuf,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

use client::{Files, Going, Transfer};
use wire::remote::{Existing, FileExists, FileOutcome, Folder, FolderEntry, ListFolder};

/// The speed is that of so long.
const SPEED_OF: Duration = Duration::from_secs(3);
/// One that is done is still shown over the picture for so long.
const DONE_FOR: Duration = Duration::from_secs(4);

/// One transfer in the list.
pub struct Row {
    pub transfer: Transfer,
    /// How much there was, and when.
    counted: VecDeque<(Instant, u64)>,
    /// Bytes a second.
    pub speed: u64,
    /// The first file that did not arrive, and why.
    pub trouble: Option<String>,
    /// When it was over.
    ended: Option<Instant>,
    /// Somebody has seen that it went wrong.
    dismissed: bool,
}

impl Row {
    /// Whether it is shown over the picture.
    fn is_carded(&self) -> bool {
        match self.transfer.state {
            Going::On => true,
            Going::Cancelled => false,
            _ if self.went_wrong().is_some() => !self.dismissed,
            _ => self.ended.is_some_and(|at| at.elapsed() < DONE_FOR),
        }
    }

    /// Why not all of it has arrived, once it is over.
    pub fn went_wrong(&self) -> Option<String> {
        let trouble = self.trouble.clone().unwrap_or_default();
        match (&self.transfer.state, self.failed()) {
            (Going::Failed(why), _) => Some(sentence(why)),
            (Going::Done, 1) if !trouble.is_empty() => Some(sentence(&trouble)),
            (Going::Done, n) if n > 0 => Some(format!("{n} files failed. {}", sentence(&trouble))),
            _ => None,
        }
    }

    /// Its name, with how many files it has if they are several.
    pub fn called(&self) -> String {
        let name = &self.transfer.name;
        match self.transfer.progress.all_files.load(Ordering::Relaxed) {
            0 | 1 => name.clone(),
            n => format!("{name} ({n} files)"),
        }
    }

    /// How much of it has come, from 0 to 1.
    #[allow(clippy::cast_precision_loss)]
    pub fn part(&self) -> Option<f32> {
        let (bytes, all) = self.size();
        all.map(|all| bytes as f32 / all.max(1) as f32)
    }

    /// How long it still takes if it goes on like this.
    pub fn left(&self) -> Option<Duration> {
        let (bytes, all) = self.size();
        let left = all?.checked_sub(bytes)?;
        (self.speed > 0).then(|| Duration::from_secs(left.div_ceil(self.speed)))
    }

    #[cfg(test)]
    pub fn ended_before(&mut self, ago: Duration) {
        self.ended = Instant::now().checked_sub(ago);
    }

    fn bytes(&self) -> u64 {
        self.transfer.progress.bytes.load(Ordering::Relaxed)
    }

    /// Bytes that have come, and all there are once that is known.
    pub fn size(&self) -> (u64, Option<u64>) {
        let all = self.transfer.progress.all_bytes.load(Ordering::Relaxed);
        let known = self.transfer.progress.all_files.load(Ordering::Relaxed) > 0;
        let bytes = self.bytes();
        (bytes, known.then(|| all.max(bytes)))
    }

    pub fn failed(&self) -> u64 {
        self.transfer.progress.failed.load(Ordering::Relaxed)
    }

    fn count(&mut self, now: Instant) {
        self.counted.push_back((now, self.bytes()));
        while self
            .counted
            .pop_front_if(|(at, _)| now - *at > SPEED_OF)
            .is_some()
        {}
        let (Some(first), Some(last)) = (self.counted.front(), self.counted.back()) else {
            return;
        };
        let took = (last.0 - first.0).as_millis().max(1);
        let bytes = u128::from(last.1.saturating_sub(first.1));
        self.speed = u64::try_from(bytes * 1000 / took).unwrap_or(u64::MAX);
    }
}

/// What a folder on the device is looked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Purpose {
    /// To put these into it.
    Send(Vec<PathBuf>),
    ReceiveFiles,
    ReceiveFolder,
    /// To see what has arrived.
    Look,
}

/// The browser for the device's folders.
pub struct Browser {
    pub purpose: Purpose,
    pub path: String,
    pub parent: String,
    pub entries: Vec<FolderEntry>,
    /// Those that are chosen, by their place in the list.
    pub chosen: BTreeSet<usize>,
    pub loading: bool,
    pub trouble: String,
    request: u32,
    /// The folder of the last time is tried first.
    may_start: bool,
}

/// What somebody wants with files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileWish {
    PickFiles,
    PickFolder,
    ReceiveFiles,
    ReceiveFolder,
    Cancel(u64),
    /// It went wrong, which need not be said any more.
    Dismiss(u64),
    /// Show where it went.
    Reveal(u64),
    /// In the browser: to this folder, or this entry, or as chosen.
    Open(String),
    Choose(usize),
    Done,
    Close,
    /// About a file that is there already.
    Decide(Existing),
    ForAll(bool),
}

/// What is to be done about it outside.
pub enum Next {
    Ask(ListFolder),
    Do(Files),
    PickFiles,
    PickFolder,
    /// Ask for a folder here to put these into.
    #[cfg_attr(not(windows), allow(dead_code))]
    PickPlace(Vec<String>),
    /// This is on this computer.
    #[cfg_attr(not(windows), allow(dead_code))]
    Reveal(String),
    /// Files were sent into this folder on the device.
    Remember(String),
}

#[derive(Default)]
pub struct State {
    /// The newest first.
    pub rows: Vec<Row>,
    pub browser: Option<Browser>,
    /// What is to be decided, one after the other.
    pub asked: VecDeque<FileExists>,
    pub for_all: bool,
    /// The folder on the device where the last transfer went.
    pub last: Option<String>,
    /// The desktop's folder on the device, once something was dropped there.
    pub desktop: Option<String>,
    requests: u32,
}

impl State {
    /// Those that are shown over the picture, in the order they began.
    pub fn carded(&self) -> Vec<&Row> {
        self.rows.iter().rev().filter(|r| r.is_carded()).collect()
    }

    /// How many are running, if there are several, and how much of them has
    /// come together: of those whose size is known.
    #[allow(clippy::cast_precision_loss)]
    pub fn overall(&self) -> Option<(usize, Option<f32>)> {
        let on = |r: &&Row| r.transfer.state == Going::On;
        let count = self.rows.iter().filter(on).count();
        let known = self.rows.iter().filter(on).map(Row::size);
        let (bytes, all) = known
            .filter_map(|(bytes, all)| Some((bytes, all?)))
            .fold((0, 0), |sum, one| (sum.0 + one.0, sum.1 + one.1));
        let part = (all > 0).then(|| bytes as f32 / all as f32);
        (count > 1).then_some((count, part))
    }

    /// Which way a transfer goes, and where to.
    pub fn way(&self, row: &Row) -> String {
        let transfer = &row.transfer;
        if !transfer.to_device {
            return format!("from the device to {}", shortened(&transfer.folder));
        }
        if self.desktop.as_ref() == Some(&transfer.folder) {
            return "to Desktop".into();
        }
        format!("to {}", shortened(&transfer.folder))
    }

    pub fn is_running(&self) -> bool {
        self.rows.iter().any(|r| r.transfer.state == Going::On)
    }

    /// Something has to be answered before the picture is worked with again.
    pub fn is_modal(&self) -> bool {
        self.browser.is_some() || !self.asked.is_empty()
    }

    /// Keeps the speeds up to date.
    pub fn count(&mut self) {
        let now = Instant::now();
        for row in &mut self.rows {
            if row.transfer.state == Going::On {
                row.count(now);
            }
        }
    }

    /// The session is over, and with it whatever was to be answered.
    pub fn over(&mut self) {
        self.browser = None;
        self.asked.clear();
    }

    pub fn transfer(&mut self, transfer: Transfer) {
        if transfer.state != Going::On {
            self.asked.retain(|e| e.transfer != transfer.id);
        }
        let ended = (transfer.state != Going::On).then(Instant::now);
        match self.rows.iter_mut().find(|r| r.transfer.id == transfer.id) {
            Some(row) => {
                row.ended = row.ended.or(ended);
                row.transfer = transfer;
            }
            None => self.rows.insert(
                0,
                Row {
                    transfer,
                    counted: VecDeque::from([(Instant::now(), 0)]),
                    speed: 0,
                    trouble: None,
                    ended,
                    dismissed: false,
                },
            ),
        }
    }

    pub fn failed(&mut self, outcome: &FileOutcome) {
        let row = self
            .rows
            .iter_mut()
            .find(|r| r.transfer.id == outcome.transfer);
        if let Some(row) = row {
            row.trouble
                .get_or_insert_with(|| format!("{}: {}", outcome.source, outcome.trouble));
        }
    }

    pub fn exists(&mut self, exists: FileExists) {
        // After a lost connection the same is asked again.
        let same = |e: &FileExists| (e.transfer, e.index) == (exists.transfer, exists.index);
        if !self.asked.iter().any(same) {
            self.asked.push_back(exists);
        }
    }

    /// Opens the browser.
    pub fn browse(&mut self, purpose: Purpose) -> Next {
        let start = self.last.clone();
        self.browser = Some(Browser {
            purpose,
            path: String::new(),
            parent: String::new(),
            entries: Vec::new(),
            chosen: BTreeSet::new(),
            loading: true,
            trouble: String::new(),
            request: 0,
            may_start: start.is_some(),
        });
        self.list(start)
    }

    /// Asks for what is in a folder, or in the one it is best to begin with.
    fn list(&mut self, path: Option<String>) -> Next {
        self.requests += 1;
        if let Some(browser) = &mut self.browser {
            browser.request = self.requests;
            browser.loading = true;
        }
        Next::Ask(ListFolder {
            request: self.requests,
            start: path.is_none(),
            path: path.unwrap_or_default(),
        })
    }

    /// A part of a folder has come.
    pub fn folder(&mut self, folder: Folder) -> Option<Next> {
        let browser = self.browser.as_mut()?;
        if folder.request != browser.request {
            return None;
        }
        if !folder.trouble.is_empty() && std::mem::take(&mut browser.may_start) {
            // It is not there any more.
            return Some(self.list(None));
        }
        if browser.loading {
            browser.entries.clear();
            browser.chosen.clear();
            browser.loading = false;
        }
        browser.may_start = false;
        browser.path = folder.path;
        browser.parent = folder.parent;
        browser.trouble = folder.trouble;
        browser.entries.extend(folder.entries);
        None
    }

    pub fn wish(&mut self, wish: FileWish) -> Vec<Next> {
        match wish {
            FileWish::PickFiles => vec![Next::PickFiles],
            FileWish::PickFolder => vec![Next::PickFolder],
            FileWish::ReceiveFiles => vec![self.browse(Purpose::ReceiveFiles)],
            FileWish::ReceiveFolder => vec![self.browse(Purpose::ReceiveFolder)],
            FileWish::Cancel(id) => vec![Next::Do(Files::Cancel(id))],
            FileWish::Dismiss(id) => {
                if let Some(row) = self.rows.iter_mut().find(|r| r.transfer.id == id) {
                    row.dismissed = true;
                }
                Vec::new()
            }
            FileWish::Reveal(id) => {
                let row = self.rows.iter().find(|r| r.transfer.id == id);
                let Some(transfer) = row.map(|r| r.transfer.clone()) else {
                    return Vec::new();
                };
                if transfer.to_device {
                    let next = self.browse(Purpose::Look);
                    drop(next);
                    vec![self.list(Some(transfer.folder))]
                } else {
                    let place = transfer.place.unwrap_or(transfer.folder);
                    vec![Next::Reveal(place)]
                }
            }
            FileWish::Open(path) => vec![self.list(Some(path))],
            FileWish::Choose(i) => {
                if let Some(browser) = &mut self.browser {
                    browser.choose(i);
                }
                Vec::new()
            }
            FileWish::Close => {
                self.browser = None;
                Vec::new()
            }
            FileWish::Done => {
                let Some(browser) = self.browser.take() else {
                    return Vec::new();
                };
                self.done(browser)
            }
            FileWish::ForAll(all) => {
                self.for_all = all;
                Vec::new()
            }
            FileWish::Decide(existing) => {
                let Some(exists) = self.asked.pop_front() else {
                    return Vec::new();
                };
                let all = std::mem::take(&mut self.for_all);
                if all {
                    self.asked.retain(|e| e.transfer != exists.transfer);
                }
                vec![Next::Do(Files::Decide {
                    transfer: exists.transfer,
                    index: exists.index,
                    existing,
                    all,
                })]
            }
        }
    }

    fn done(&mut self, browser: Browser) -> Vec<Next> {
        let chosen = browser.sources();
        match browser.purpose {
            Purpose::Send(sources) => {
                self.last = Some(browser.path.clone());
                vec![
                    Next::Remember(browser.path.clone()),
                    Next::Do(Files::Send(sources, browser.path)),
                ]
            }
            Purpose::ReceiveFiles | Purpose::ReceiveFolder if !chosen.is_empty() => {
                self.last = Some(browser.path.clone());
                vec![Next::Remember(browser.path), Next::PickPlace(chosen)]
            }
            _ => Vec::new(),
        }
    }
}

impl Browser {
    /// Takes an entry, or not any more.
    fn choose(&mut self, i: usize) {
        let Some(entry) = self.entries.get(i) else {
            return;
        };
        match self.purpose {
            Purpose::ReceiveFiles if !entry.folder => {
                if !self.chosen.remove(&i) {
                    self.chosen.insert(i);
                }
            }
            Purpose::ReceiveFolder if entry.folder => {
                let was = self.chosen.remove(&i);
                self.chosen.clear();
                if !was {
                    self.chosen.insert(i);
                }
            }
            _ => {}
        }
    }

    /// What would be received now: a folder that is open and nothing chosen in
    /// it is meant itself.
    pub fn sources(&self) -> Vec<String> {
        let chosen = self.chosen.iter().filter_map(|i| self.entries.get(*i));
        let chosen: Vec<String> = chosen.map(|e| e.path.clone()).collect();
        if chosen.is_empty() && self.purpose == Purpose::ReceiveFolder && !self.path.is_empty() {
            return vec![self.path.clone()];
        }
        chosen
    }

    /// Whether this folder will do.
    pub fn is_ready(&self) -> bool {
        let there = !self.loading && self.trouble.is_empty() && !self.path.is_empty();
        match self.purpose {
            Purpose::Send(_) => there,
            Purpose::ReceiveFiles | Purpose::ReceiveFolder => !self.sources().is_empty(),
            Purpose::Look => true,
        }
    }
}

/// A reason as a sentence.
pub fn sentence(reason: &str) -> String {
    let mut letters = reason.chars();
    let Some(first) = letters.next() else {
        return String::new();
    };
    let text: String = first.to_uppercase().chain(letters).collect();
    if text.ends_with('.') {
        text
    } else {
        text + "."
    }
}

/// A path that is too long for a line, without its middle.
fn shortened(path: &str) -> String {
    const LONGEST: usize = 44;
    let parts: Vec<&str> = path.split(['/', '\\']).filter(|p| !p.is_empty()).collect();
    let [first, second, .., last] = parts[..] else {
        return path.to_owned();
    };
    if path.chars().count() <= LONGEST {
        return path.to_owned();
    }
    let slash = if path.contains('\\') { '\\' } else { '/' };
    let start = if path.starts_with('/') { "/" } else { "" };
    format!("{start}{first}{slash}{second}{slash}…{slash}{last}")
}

/// How long something still takes, for people.
pub fn lasts(left: Duration) -> String {
    match left.as_secs() {
        s @ 0..60 => format!("{s} s left"),
        s @ 60..3600 => format!("{} min left", s.div_ceil(60)),
        s => format!("{} h {} min left", s / 3600, s / 60 % 60),
    }
}

/// A size for people.
#[allow(clippy::cast_precision_loss)]
pub fn sized(bytes: u64) -> String {
    let units = ["KB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut size = bytes as f64;
    let mut unit = "B";
    for next in units {
        if size < 999.5 {
            break;
        }
        size /= 1000.0;
        unit = next;
    }
    if size < 9.95 {
        format!("{size:.1} {unit}")
    } else {
        format!("{size:.0} {unit}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, folder: bool) -> FolderEntry {
        FolderEntry {
            name: name.into(),
            path: format!("C:\\{name}"),
            folder,
            ..FolderEntry::default()
        }
    }

    /// Opens the browser at a folder with these two in it.
    fn opened(purpose: Purpose) -> State {
        let mut state = State::default();
        let Next::Ask(asked) = state.browse(purpose) else {
            panic!("it asks for a folder")
        };
        assert!(asked.start);
        let folder = Folder {
            request: asked.request,
            path: "C:\\".into(),
            entries: vec![entry("a", true), entry("b.txt", false)],
            last: true,
            ..Folder::default()
        };
        assert!(state.folder(folder).is_none());
        state
    }

    #[test]
    fn files_and_folders_are_chosen_as_they_are_meant() {
        let mut state = opened(Purpose::ReceiveFiles);
        let sources = |s: &State| s.browser.as_ref().map(Browser::sources).unwrap_or_default();
        assert!(sources(&state).is_empty());
        state.wish(FileWish::Choose(0));
        assert!(sources(&state).is_empty(), "a folder is no file");
        state.wish(FileWish::Choose(1));
        assert_eq!(sources(&state), ["C:\\b.txt"]);
        let next = state.wish(FileWish::Done);
        assert!(matches!(&next[..], [Next::Remember(p), Next::PickPlace(s)]
            if p == "C:\\" && s == &["C:\\b.txt"]));
        assert!(!state.is_modal());

        let mut state = opened(Purpose::ReceiveFolder);
        assert_eq!(sources(&state), ["C:\\"], "the one that is open");
        state.wish(FileWish::Choose(1));
        assert_eq!(sources(&state), ["C:\\"]);
        state.wish(FileWish::Choose(0));
        assert_eq!(sources(&state), ["C:\\a"]);
    }

    #[test]
    fn a_folder_that_is_gone_is_not_where_it_begins() {
        let mut state = State {
            last: Some("D:\\gone".into()),
            ..State::default()
        };
        let Next::Ask(first) = state.browse(Purpose::ReceiveFiles) else {
            panic!("it asks for a folder")
        };
        assert_eq!((first.path.as_str(), first.start), ("D:\\gone", false));
        let gone = |request| Folder {
            request,
            trouble: "it is not there any more".into(),
            ..Folder::default()
        };
        let Some(Next::Ask(second)) = state.folder(gone(first.request)) else {
            panic!("it asks again")
        };
        assert!(second.start);
        // An answer to what was asked before is late.
        assert!(state.folder(gone(first.request)).is_none());
        assert!(state.browser.as_ref().is_some_and(|b| b.loading));
    }

    #[test]
    fn one_answer_for_all_is_for_all_of_the_same_transfer() {
        let mut state = State::default();
        for (transfer, index) in [(1, 0), (1, 0), (1, 1), (2, 0)] {
            state.exists(FileExists {
                transfer,
                index,
                ..FileExists::default()
            });
        }
        assert_eq!(state.asked.len(), 3);
        state.wish(FileWish::ForAll(true));
        let next = state.wish(FileWish::Decide(Existing::Skip));
        assert!(matches!(
            next[..],
            [Next::Do(Files::Decide {
                transfer: 1,
                index: 0,
                existing: Existing::Skip,
                all: true
            })]
        ));
        assert_eq!((state.asked.len(), state.for_all), (1, false));
    }

    #[test]
    fn what_is_left_is_said_in_few_words() {
        let all = [0, 59, 60, 61, 3599, 3660].map(|s| lasts(Duration::from_secs(s)));
        let expected = ["0 s", "59 s", "1 min", "2 min", "60 min", "1 h 1 min"];
        assert_eq!(all, expected.map(|e| format!("{e} left")));
        let short = "C:\\Users\\ada\\Reports";
        assert_eq!(shortened(short), short);
        let long = "C:\\Users\\ada\\Documents\\2026\\December\\The last week\\Reports";
        assert_eq!(shortened(long), "C:\\Users\\…\\Reports");
    }

    #[test]
    fn sizes_are_short() {
        let all = [0, 999, 1000, 9_960, 999_400, 999_600, 2_000_000_000];
        let expected = [
            "0 B", "999 B", "1.0 KB", "10 KB", "999 KB", "1.0 MB", "2.0 GB",
        ];
        assert_eq!(all.map(sized), expected);
    }
}
