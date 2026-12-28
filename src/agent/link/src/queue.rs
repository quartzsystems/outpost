// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What must reach the server even if that takes days: minute rows, alert
//! events, what became of runs and of updates, kept in files until the server says it has
//! them.
//!
//! A queue is one file that only grows: records are added at its end, and so
//! is a note of what the server has acknowledged. It is written anew, without
//! what is done with, once enough of it is. Every entry carries a checksum;
//! reading stops at the first that is wrong, which is where the power went.

use std::{
    collections::VecDeque,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use tokio::{
    sync::Notify,
    time::{Instant, sleep_until},
};
use wire::{
    MAX_MESSAGE_BYTES, MAX_PART_BYTES, Message, Queue as Name, Record, Records, record::Body,
};

use crate::share_of;

/// How much a queue keeps; beyond either, the oldest go.
#[derive(Debug, Clone, Copy)]
struct Limits {
    records: usize,
    bytes: u64,
}

/// Seven days of minutes. With what a file holds beyond its records, and its
/// copy while it is written anew, this and the alerts stay within 50 MB.
const MINUTES: Limits = Limits {
    records: 7 * 24 * 60,
    bytes: 16 << 20,
};
/// Alert events have a file of their own, so minutes never push them out.
const ALERTS: Limits = Limits {
    records: 50_000,
    bytes: 4 << 20,
};

/// What runs came to and what they printed, at most 1 MB each: enough for
/// everything a device held when it lost its connection.
const RUNS: Limits = Limits {
    records: 100_000,
    bytes: 48 << 20,
};

/// What installing updates came to: a year of them, many times over.
const INSTALLS: Limits = Limits {
    records: 20_000,
    bytes: 8 << 20,
};

/// The file is written anew when this much of it, and a quarter of what is
/// still wanted, is done with.
const WASTE: u64 = 64 << 10;

/// Added to the numbers whenever the queue is opened. Records a full disk
/// could not take were numbered, and perhaps delivered, without a trace in
/// the file; their numbers must not be used again.
const SKIP: u64 = 1 << 20;

/// Length, checksum, kind.
const HEAD: usize = 9;
const START: u8 = 1;
const RECORD: u8 = 2;
const ACKNOWLEDGED: u8 = 3;
/// Anything longer is damage: it would not fit a message.
const LONGEST: usize = MAX_MESSAGE_BYTES - 1024;

fn entry(kind: u8, parts: &[&[u8]]) -> Vec<u8> {
    let mut bytes = vec![0; HEAD - 1];
    bytes.push(kind);
    for part in parts {
        bytes.extend_from_slice(part);
    }
    let length = u32::try_from(bytes.len() - HEAD).unwrap_or(u32::MAX);
    let sum = crc32fast::hash(&bytes[HEAD - 1..]);
    bytes[..4].copy_from_slice(&length.to_le_bytes());
    bytes[4..8].copy_from_slice(&sum.to_le_bytes());
    bytes
}

/// The entry at the start of `bytes`: its kind and contents, and how long it
/// is as a whole.
fn read_entry(bytes: &[u8]) -> Option<(u8, &[u8], usize)> {
    let (length, rest) = bytes.split_first_chunk::<4>()?;
    let (sum, rest) = rest.split_first_chunk::<4>()?;
    let length = usize::try_from(u32::from_le_bytes(*length)).ok()?;
    if length > LONGEST {
        return None;
    }
    let body = rest.get(..=length)?;
    if crc32fast::hash(body) != u32::from_le_bytes(*sum) {
        return None;
    }
    let (kind, contents) = body.split_first()?;
    Some((*kind, contents, HEAD + length))
}

fn number(bytes: &[u8]) -> Option<(u64, &[u8])> {
    let (n, rest) = bytes.split_first_chunk::<8>()?;
    Some((u64::from_le_bytes(*n), rest))
}

enum Place {
    File {
        at: u64,
        length: usize,
    },
    /// The disk would not take it.
    Memory(Vec<u8>),
}

struct Waiting {
    sequence: u64,
    place: Place,
    since: Instant,
}

impl Waiting {
    fn bytes(&self) -> u64 {
        let length = match &self.place {
            Place::File { length, .. } => *length,
            Place::Memory(record) => record.len(),
        };
        (HEAD + 8 + length) as u64
    }
}

/// One queue and its file.
struct Queue {
    name: Name,
    path: PathBuf,
    limits: Limits,
    /// `None` while there is no writing to it.
    file: Option<File>,
    /// Where the next entry goes.
    end: u64,
    id: u64,
    next: u64,
    waiting: VecDeque<Waiting>,
    /// Bytes of `waiting`.
    wanted: u64,
    /// Bytes to get rid of before writing it anew is worth another try.
    waste: u64,
}

impl Queue {
    fn open(path: PathBuf, name: Name, limits: Limits) -> Self {
        let mut queue = Self {
            name,
            path,
            limits,
            file: None,
            end: 0,
            id: 0,
            next: 1,
            waiting: VecDeque::new(),
            wanted: 0,
            waste: WASTE,
        };
        if let Err(e) = queue.load() {
            tracing::warn!(path = %queue.path.display(), error = %e, "cannot read the queue");
        }
        if queue.id == 0 {
            // A new one, or one that is lost: the server must not take its
            // numbers for those of another.
            queue.id = random();
        }
        if let Err(e) = queue.rewrite() {
            queue.complain(&e);
        }
        queue.trim();
        queue
    }

    fn complain(&self, e: &io::Error) {
        tracing::warn!(path = %self.path.display(), error = %e, "cannot write the queue");
    }

    fn load(&mut self) -> io::Result<()> {
        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        self.file = Some(File::open(&self.path)?);
        let mut at = 0;
        while let Some((kind, contents, length)) = read_entry(&bytes[at..]) {
            let Some((n, rest)) = number(contents) else {
                break;
            };
            match kind {
                START => {
                    self.id = n;
                    self.next = number(rest).map_or(1, |(next, _)| next);
                }
                RECORD => {
                    self.next = n.saturating_add(1);
                    self.push_waiting(
                        n,
                        Place::File {
                            at: (at + length - rest.len()) as u64,
                            length: rest.len(),
                        },
                    );
                }
                ACKNOWLEDGED => self.forget(n),
                // From a newer version.
                _ => {}
            }
            at += length;
        }
        if at < bytes.len() {
            tracing::warn!(
                path = %self.path.display(),
                bytes = bytes.len() - at,
                "dropped the damaged end of the queue"
            );
        }
        self.next = self.next.saturating_add(SKIP);
        Ok(())
    }

    fn push_waiting(&mut self, sequence: u64, place: Place) {
        let waiting = Waiting {
            sequence,
            place,
            since: Instant::now(),
        };
        self.wanted += waiting.bytes();
        self.waiting.push_back(waiting);
    }

    fn pop(&mut self) {
        if let Some(gone) = self.waiting.pop_front() {
            self.wanted -= gone.bytes();
        }
    }

    /// Drops everything up to and including this number.
    fn forget(&mut self, sequence: u64) {
        while self.waiting.front().is_some_and(|w| w.sequence <= sequence) {
            self.pop();
        }
    }

    fn push(&mut self, body: Body, sync: bool) {
        let sequence = self.next;
        self.next += 1;
        // Its number is written beside it.
        let record = Record {
            sequence: 0,
            body: Some(body),
        }
        .encode_to_vec();
        let place = match self.append(&entry(RECORD, &[&sequence.to_le_bytes(), &record]), sync) {
            Ok(at) => Place::File {
                at: at + (HEAD + 8) as u64,
                length: record.len(),
            },
            Err(e) => {
                self.complain(&e);
                Place::Memory(record)
            }
        };
        self.push_waiting(sequence, place);
        self.trim();
    }

    /// Writes at the end, and to the disk itself if it matters. Returns where
    /// it begins.
    fn append(&mut self, bytes: &[u8], sync: bool) -> io::Result<u64> {
        if self.file.is_none() {
            self.rewrite()?;
        }
        let at = self.end;
        let Some(file) = &mut self.file else {
            return Err(io::ErrorKind::NotFound.into());
        };
        let written = (|| {
            file.seek(SeekFrom::Start(at))?;
            file.write_all(bytes)?;
            if sync { file.sync_data() } else { Ok(()) }
        })();
        if let Err(e) = written {
            // Half an entry would hide whatever came after it.
            let _ = file.set_len(at);
            return Err(e);
        }
        self.end += bytes.len() as u64;
        Ok(at)
    }

    fn acknowledge(&mut self, id: u64, sequence: u64) {
        if id != self.id || self.waiting.front().is_none_or(|w| w.sequence > sequence) {
            return;
        }
        self.forget(sequence);
        // Unwritten it costs a resend, which the server ignores.
        if let Err(e) = self.append(&entry(ACKNOWLEDGED, &[&sequence.to_le_bytes()]), false) {
            self.complain(&e);
        }
        self.tidy();
    }

    /// Drops the oldest beyond the limits.
    fn trim(&mut self) {
        let mut last = None;
        while self.waiting.len() > self.limits.records || self.wanted > self.limits.bytes {
            last = self.waiting.front().map(|w| w.sequence);
            self.pop();
        }
        if let Some(last) = last {
            if let Err(e) = self.append(&entry(ACKNOWLEDGED, &[&last.to_le_bytes()]), false) {
                self.complain(&e);
            }
            self.tidy();
        }
    }

    fn tidy(&mut self) {
        let waste = self.end.saturating_sub(self.wanted);
        if waste < self.waste.max(self.wanted / 4) {
            return;
        }
        match self.rewrite() {
            Ok(()) => self.waste = WASTE,
            Err(e) => {
                self.complain(&e);
                self.waste = waste + WASTE;
            }
        }
    }

    fn read(&mut self, index: usize) -> io::Result<Vec<u8>> {
        let (at, length) = match self.waiting.get(index).map(|w| &w.place) {
            Some(Place::Memory(record)) => return Ok(record.clone()),
            Some(Place::File { at, length }) => (*at, *length),
            None => return Err(io::ErrorKind::NotFound.into()),
        };
        let Some(file) = &mut self.file else {
            return Err(io::ErrorKind::NotFound.into());
        };
        let mut record = vec![0; length];
        file.seek(SeekFrom::Start(at))?;
        file.read_exact(&mut record)?;
        Ok(record)
    }

    /// Writes the file anew with only what is waiting, and replaces the old
    /// one with it.
    fn rewrite(&mut self) -> io::Result<()> {
        let mut bytes = entry(START, &[&self.id.to_le_bytes(), &self.next.to_le_bytes()]);
        let mut places = Vec::with_capacity(self.waiting.len());
        for i in 0..self.waiting.len() {
            let record = self.read(i)?;
            let sequence = self.waiting[i].sequence.to_le_bytes();
            bytes.extend(entry(RECORD, &[&sequence, &record]));
            places.push(Place::File {
                at: (bytes.len() - record.len()) as u64,
                length: record.len(),
            });
        }
        // START's number counts what follows it; a file that ends here must
        // still go on from the latest.
        if self
            .waiting
            .back()
            .is_some_and(|w| w.sequence + 1 < self.next)
        {
            bytes.extend(entry(
                START,
                &[&self.id.to_le_bytes(), &self.next.to_le_bytes()],
            ));
        }
        // Windows does not replace an open file. If this fails, the old one
        // is as it was.
        let old = self.file.take();
        drop(old);
        let written = crate::write_private(&self.path, &bytes);
        self.file = Some(open(&self.path)?);
        written?;
        self.end = bytes.len() as u64;
        for (waiting, place) in self.waiting.iter_mut().zip(places) {
            waiting.place = place;
        }
        Ok(())
    }

    /// The oldest records, as many as fit one message.
    fn batch(&mut self, most: usize) -> Option<Records> {
        let mut records = Vec::new();
        let mut bytes = 0;
        for i in 0..self.waiting.len().min(most) {
            let read = self
                .read(i)
                .and_then(|r| Record::decode(&*r).map_err(io::Error::other));
            let mut record = match read {
                Ok(record) => record,
                Err(e) => {
                    self.complain(&e);
                    // Sent empty, so that the queue goes on without it.
                    Record::default()
                }
            };
            record.sequence = self.waiting[i].sequence;
            bytes += record.encoded_len() + 8;
            if bytes > MAX_PART_BYTES && !records.is_empty() {
                break;
            }
            records.push(record);
        }
        (!records.is_empty()).then(|| Records {
            queue: self.name.into(),
            queue_id: self.id,
            records,
        })
    }
}

fn open(path: &Path) -> io::Result<File> {
    OpenOptions::new().read(true).write(true).open(path)
}

fn random() -> u64 {
    let mut bytes = [0; 8];
    if getrandom::fill(&mut bytes).is_err() {
        return std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.as_secs());
    }
    u64::from_le_bytes(bytes).max(1)
}

/// The queues of a device.
#[derive(Clone)]
pub struct Queues(Arc<Inner>);

struct Inner {
    /// Alerts, runs, minutes, installs.
    queues: [Mutex<Queue>; 4],
    added: Notify,
}

impl Queues {
    /// Opens the queues in this directory, new ones if there are none.
    /// Without a disk to write to they work from memory.
    pub fn open(directory: &Path) -> Self {
        let open =
            |file: &str, name, limits| Mutex::new(Queue::open(directory.join(file), name, limits));
        Self(Arc::new(Inner {
            queues: [
                open("alerts.queue", Name::Alerts, ALERTS),
                open("runs.queue", Name::Runs, RUNS),
                open("minutes.queue", Name::Minutes, MINUTES),
                open("installs.queue", Name::Installs, INSTALLS),
            ],
            added: Notify::new(),
        }))
    }

    fn queue(&self, index: usize) -> MutexGuard<'_, Queue> {
        self.0.queues[index]
            .lock()
            .unwrap_or_else(|p| p.into_inner())
    }

    /// Keeps a record until the server has it: it is on the disk when this
    /// returns.
    pub fn push(&self, body: Body) {
        self.push_all(vec![body]);
    }

    /// The same for several, which are written to the disk as one.
    pub fn push_all(&self, bodies: Vec<Body>) {
        let mut left = bodies.len();
        if left == 0 {
            return;
        }
        for body in bodies {
            let index = match body {
                Body::Alert(_) => 0,
                Body::RunState(_) | Body::RunOutput(_) => 1,
                Body::Minute(_) => 2,
                Body::UpdateInstall(_) => 3,
            };
            left -= 1;
            self.queue(index).push(body, left == 0);
        }
        self.0.added.notify_one();
    }

    /// Everything that is waiting, for tests.
    #[doc(hidden)]
    pub fn bodies(&self) -> Vec<Body> {
        let mut bodies = Vec::new();
        for i in 0..self.0.queues.len() {
            let mut queue = self.queue(i);
            for n in 0..queue.waiting.len() {
                let record = queue.read(n).ok().and_then(|r| Record::decode(&*r).ok());
                bodies.extend(record.and_then(|r| r.body));
            }
        }
        bodies
    }

    /// How many alert events, records of runs, minutes and installs are
    /// waiting.
    pub fn waiting(&self) -> [usize; 4] {
        [0, 1, 2, 3].map(|i| self.queue(i).waiting.len())
    }
}

/// How a connection empties a queue.
#[derive(Debug, Clone, Copy)]
struct Pace {
    /// Records in one message.
    most: usize,
    /// A backlog waits up to this long after connecting.
    start: Duration,
    /// Between a backlog's messages.
    between: Duration,
    /// New records wait up to this long, the same for all of one connection,
    /// so that not every device sends as the minute turns.
    phase: Duration,
}

const PACES: [Pace; 4] = [
    Pace {
        most: 200,
        start: Duration::ZERO,
        between: Duration::from_millis(100),
        phase: Duration::ZERO,
    },
    // Somebody may be waiting for these.
    Pace {
        most: 200,
        start: Duration::ZERO,
        between: Duration::ZERO,
        phase: Duration::ZERO,
    },
    Pace {
        most: 60,
        start: Duration::from_secs(15),
        between: Duration::from_secs(2),
        phase: Duration::from_secs(10),
    },
    // An update that is over may let someone go on.
    Pace {
        most: 100,
        start: Duration::ZERO,
        between: Duration::from_millis(100),
        phase: Duration::ZERO,
    },
];

/// Without an answer for this long, records are sent again.
const ANSWER_LIMIT: Duration = Duration::from_secs(60);

#[derive(Clone, Copy)]
struct Turn {
    /// The last number sent, until it is acknowledged.
    sent: Option<u64>,
    /// Not before.
    at: Instant,
    phase: Duration,
}

/// One connection's way through the queues.
pub(crate) struct Sending {
    queues: Option<Queues>,
    turns: [Turn; 4],
}

impl Sending {
    pub fn new(queues: Option<Queues>) -> Self {
        let now = Instant::now();
        Self {
            queues,
            turns: PACES.map(|p| Turn {
                sent: None,
                at: now + share_of(p.start),
                phase: share_of(p.phase),
            }),
        }
    }

    /// The next records to send, once it is their turn.
    pub async fn next(&mut self) -> Records {
        let Some(queues) = self.queues.clone() else {
            return std::future::pending().await;
        };
        loop {
            let now = Instant::now();
            let mut wake: Option<Instant> = None;
            for (i, turn) in self.turns.iter_mut().enumerate() {
                let mut queue = queues.queue(i);
                let Some(first) = queue.waiting.front() else {
                    continue;
                };
                let at = turn.at.max(first.since + turn.phase);
                if at > now {
                    wake = Some(wake.map_or(at, |w| w.min(at)));
                } else if let Some(records) = queue.batch(PACES[i].most) {
                    turn.sent = records.records.last().map(|r| r.sequence);
                    turn.at = now + ANSWER_LIMIT;
                    return records;
                }
            }
            tokio::select! {
                () = queues.0.added.notified() => {}
                () = async {
                    match wake {
                        Some(at) => sleep_until(at).await,
                        None => std::future::pending().await,
                    }
                } => {}
            }
        }
    }

    pub fn acknowledged(&mut self, a: &wire::Acknowledge) {
        let Some(queues) = &self.queues else { return };
        let i = match a.queue() {
            Name::Alerts => 0,
            Name::Runs => 1,
            Name::Minutes => 2,
            Name::Installs => 3,
            Name::Unspecified => return,
        };
        queues.queue(i).acknowledge(a.queue_id, a.sequence);
        let turn = &mut self.turns[i];
        if turn.sent.is_some_and(|sent| a.sequence >= sent) {
            turn.sent = None;
            let between = PACES[i].between;
            turn.at = Instant::now() + between + share_of(between / 2);
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use wire::{Acknowledge, AlertEvent, Minute};

    use super::*;

    const SMALL: Limits = Limits {
        records: 100,
        bytes: 1 << 20,
    };

    fn minute(at: i64) -> Body {
        Body::Minute(Minute {
            at,
            ..Minute::default()
        })
    }

    fn at(r: &Record) -> i64 {
        match &r.body {
            Some(Body::Minute(m)) => m.at,
            other => panic!("{other:?}"),
        }
    }

    fn times(q: &mut Queue) -> Vec<i64> {
        q.batch(usize::MAX)
            .map_or_else(Vec::new, |b| b.records.iter().map(at).collect())
    }

    fn new(path: &Path, limits: Limits) -> Queue {
        Queue::open(path.to_owned(), Name::Minutes, limits)
    }

    #[test]
    fn records_stay_until_they_are_acknowledged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("q");
        let mut q = new(&path, SMALL);
        for i in 1..=5 {
            q.push(minute(i), true);
        }
        let first = q.batch(3).unwrap();
        assert_eq!(first.records.len(), 3);
        let id = first.queue_id;
        // Of another queue: means nothing here.
        q.acknowledge(id ^ 1, 5);
        assert_eq!(times(&mut q), [1, 2, 3, 4, 5]);
        q.acknowledge(id, first.records[2].sequence);
        assert_eq!(times(&mut q), [4, 5]);

        // The same after a restart, under numbers never used before.
        drop(q);
        let mut q = new(&path, SMALL);
        q.push(minute(6), true);
        let batch = q.batch(10).unwrap();
        assert_eq!(batch.queue_id, id);
        assert_eq!(batch.records.iter().map(at).collect::<Vec<_>>(), [4, 5, 6]);
        let numbers: Vec<_> = batch.records.iter().map(|r| r.sequence).collect();
        assert_eq!(numbers[..2], [4, 5]);
        assert!(numbers[2] > SKIP);

        // And once it is empty, too.
        q.acknowledge(id, numbers[2]);
        drop(q);
        let mut q = new(&path, SMALL);
        q.push(minute(7), true);
        assert!(q.batch(1).unwrap().records[0].sequence > numbers[2]);
    }

    #[test]
    fn a_torn_end_costs_only_itself() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("q");
        let mut q = new(&path, SMALL);
        for i in 1..=3 {
            q.push(minute(i), true);
        }
        drop(q);
        let whole = fs::read(&path).unwrap();
        for cut in 1..(HEAD + 8) {
            fs::write(&path, &whole[..whole.len() - cut]).unwrap();
            let mut q = new(&path, SMALL);
            q.push(minute(4), true);
            drop(q);
            assert_eq!(times(&mut new(&path, SMALL)), [1, 2, 4], "{cut}");
        }
        // Zeros, as some file systems leave after a power loss.
        let mut zeros = whole.clone();
        zeros.extend([0; 100]);
        fs::write(&path, &zeros).unwrap();
        assert_eq!(times(&mut new(&path, SMALL)), [1, 2, 3]);
        // Nothing left to read: a new queue, with another id.
        let before = new(&path, SMALL).id;
        fs::write(&path, b"garbage, not a queue").unwrap();
        let mut q = new(&path, SMALL);
        assert_ne!(q.id, before);
        assert!(times(&mut q).is_empty());
    }

    #[test]
    fn the_oldest_go_first_and_the_file_stays_small() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("q");
        let mut q = new(&path, SMALL);
        for i in 1..=500 {
            q.push(
                Body::Minute(Minute {
                    at: i,
                    volumes: vec![wire::VolumeUse {
                        name: "v".repeat(500),
                        ..Default::default()
                    }],
                    ..Minute::default()
                }),
                true,
            );
        }
        let batch = q.batch(usize::MAX).unwrap();
        assert!(batch.records.len() < 100 && batch.encoded_len() <= MAX_PART_BYTES);
        assert_eq!((q.waiting.len(), q.waiting[0].sequence), (100, 401));
        assert!(fs::metadata(&path).unwrap().len() < 3 * WASTE);
        assert!(q.wanted < q.end);
        drop(q);
        assert_eq!(new(&path, SMALL).waiting.len(), 100);

        let mut q = new(
            &path,
            Limits {
                records: 100,
                bytes: 500,
            },
        );
        q.push(minute(501), true);
        assert!(q.wanted <= 500);
        assert_eq!(times(&mut q), [501]);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn without_a_disk_it_works_from_memory_and_catches_up() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gone").join("q");
        let mut q = new(&path, SMALL);
        q.push(minute(1), true);
        q.push(minute(2), true);
        assert_eq!(times(&mut q), [1, 2]);
        fs::create_dir(dir.path().join("gone")).unwrap();
        q.push(minute(3), true);
        drop(q);
        assert_eq!(times(&mut new(&path, SMALL)), [1, 2, 3]);
    }

    fn acknowledge(records: &Records) -> Acknowledge {
        Acknowledge {
            queue: records.queue,
            queue_id: records.queue_id,
            sequence: records.records.last().unwrap().sequence,
        }
    }

    #[tokio::test(start_paused = true)]
    async fn alerts_go_first_and_a_backlog_goes_slowly() {
        let dir = tempfile::tempdir().unwrap();
        let queues = Queues::open(dir.path());
        for i in 0..150 {
            queues.push(minute(i));
        }
        queues.push(Body::Alert(AlertEvent::default()));
        let mut sending = Sending::new(Some(queues.clone()));
        let began = Instant::now();
        let alerts = sending.next().await;
        assert_eq!(alerts.queue(), Name::Alerts);
        assert_eq!(began.elapsed(), Duration::ZERO);

        // No answer to the alerts does not hold up the minutes.
        let first = sending.next().await;
        assert_eq!((first.queue(), first.records.len()), (Name::Minutes, 60));
        sending.acknowledged(&acknowledge(&alerts));
        sending.acknowledged(&acknowledge(&first));
        let began = Instant::now();
        let second = sending.next().await;
        assert_eq!(at(&second.records[0]), 60);
        assert!(began.elapsed() >= Duration::from_secs(2));

        // The answer was lost: the same again, after a while.
        let began = Instant::now();
        assert_eq!(sending.next().await, second);
        assert!(began.elapsed() >= ANSWER_LIMIT - Duration::from_millis(5));
        sending.acknowledged(&acknowledge(&second));
        assert_eq!(sending.next().await.records.len(), 30);
        assert_eq!(queues.waiting(), [0, 0, 30, 0]);
    }

    #[tokio::test(start_paused = true)]
    async fn what_a_run_printed_arrives_in_order_and_without_pauses() {
        let dir = tempfile::tempdir().unwrap();
        let queues = Queues::open(dir.path());
        for i in 0..40 {
            queues.push(Body::RunOutput(wire::RunOutput {
                position: i * 16_000,
                text: "x".repeat(16_000),
                ..Default::default()
            }));
        }
        // With as many rows as a task may have.
        queues.push(Body::RunState(wire::RunState {
            rows: vec![
                wire::RowState {
                    row_id: "r".repeat(64),
                    rounds: 1000,
                    ..Default::default()
                };
                500
            ],
            ..Default::default()
        }));
        drop(queues);
        let queues = Queues::open(dir.path());
        let mut sending = Sending::new(Some(queues.clone()));
        let began = Instant::now();
        let mut got = Vec::new();
        while queues.waiting()[1] > 0 {
            let records = sending.next().await;
            assert!(records.encoded_len() < MAX_MESSAGE_BYTES);
            sending.acknowledged(&acknowledge(&records));
            got.extend(records.records);
        }
        assert_eq!(got.len(), 41);
        assert!(matches!(&got[40].body, Some(Body::RunState(s)) if s.rows.len() == 500));
        assert!(got.is_sorted_by_key(|r| r.sequence));
        assert!(began.elapsed() < Duration::from_millis(100));
    }
}
