// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What travels behind the pictures: files, copied text and pictures,
//! screenshots, printed pages.
//!
//! It shares the line with the screen and may not make it wait. That it is
//! only sent when there is nothing else to send is not enough: what is once on
//! its way is ahead of the next picture. So only so much is on its way at a
//! time that it hardly waits anywhere ([`Window`]): whoever takes it says how
//! much has come, and what took longer than the quickest lately has waited
//! somewhere. Then there is less at a time; else more. A picture on its way
//! counts as waiting, too, so pictures take from this what they need and not
//! the other way round.
//!
//! Between several kinds of it the line is shared by weight ([`Turns`]).
//! [`Behind`] is what a side has waiting to be sent in this way, and [`Taken`]
//! counts what has come from the other.

use std::{
    collections::VecDeque,
    sync::{Arc, Condvar, Mutex, MutexGuard},
};

use wire::remote::{
    AllSent, BlobPart, BulkSeen, ClipboardPart, DeviceMessage, FileBegin, FileEnd, FilePiece,
    Folder, ViewerMessage,
};

/// The largest piece, well within a frame, and the smallest.
const LARGEST: usize = 32 * 1024;
const SMALLEST: usize = 4 * 1024;
/// So long may it wait on the way: less than makes the pictures' own rate
/// go down.
const WAITS_US: i64 = 6_000;
const FIRST: f64 = 64.0 * 1024.0;
const LEAST: f64 = 8.0 * 1024.0;
const MOST: f64 = 16.0 * 1024.0 * 1024.0;
/// How far back the quickest is looked for.
const BASE_US: i64 = 30_000_000;
/// Some take longer without any queue, as over the air. What waits in one makes
/// all of them wait: only what even the quickest within this time waited counts.
const LATELY_US: i64 = 25_000;
/// And only within so many: on a slow line less is on its way in that time.
const LATELY: usize = 6;
/// The line is left empty for a moment this often: else what always waits
/// a little would be taken for the way itself.
const EMPTY_EVERY_US: i64 = 10_000_000;

/// How much may be on its way.
#[derive(Debug)]
pub struct Window {
    /// In bytes.
    size: f64,
    /// Until something has waited, it grows quickly.
    opening: bool,
    /// How much was sent and has come, since the two were joined.
    sent: u64,
    seen: u64,
    /// Up to which byte, and when that was sent.
    on_the_way: VecDeque<(u64, i64)>,
    /// When it was, and how long it took: only those quicker than all after.
    took: VecDeque<(i64, i64)>,
    /// The latest ones, whether quick or not.
    lately: VecDeque<(i64, i64)>,
    emptied: Option<i64>,
    emptying: bool,
    /// When it was last cut: once in each round, to see what comes of it.
    cut: i64,
}

impl Default for Window {
    fn default() -> Self {
        Self {
            size: FIRST,
            opening: true,
            sent: 0,
            seen: 0,
            on_the_way: VecDeque::new(),
            took: VecDeque::new(),
            lately: VecDeque::new(),
            emptied: None,
            emptying: false,
            cut: i64::MIN / 2,
        }
    }
}

/// Adds how long something took, and gives the least there was.
fn least(of: &mut VecDeque<(i64, i64)>, now: i64, took: i64) -> i64 {
    while of.pop_back_if(|(_, t)| *t >= took).is_some() {}
    of.push_back((now, took));
    while of.pop_front_if(|(at, _)| now - *at > BASE_US).is_some() {}
    of.front().map_or(took, |(_, t)| *t)
}

impl Window {
    /// How large the next piece may be; `None` while enough is on its way.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub fn room(&self) -> Option<usize> {
        let on_the_way = self.sent - self.seen;
        if on_the_way == 0 {
            // There is always something under way, however slow the line.
            return Some(((self.size / 4.0) as usize).clamp(SMALLEST, LARGEST));
        }
        let room = (self.size - on_the_way as f64) as usize;
        let piece = ((self.size / 4.0) as usize).clamp(SMALLEST, LARGEST);
        (!self.emptying && room >= piece).then_some(piece)
    }

    pub fn sent(&mut self, bytes: u64, now: i64) {
        if bytes == 0 {
            return;
        }
        self.sent += bytes;
        self.on_the_way.push_back((self.sent, now));
    }

    /// So many bytes have come since the two were joined.
    pub fn seen(&mut self, bytes: u64, now: i64) {
        // Nobody can have what was not sent.
        let bytes = bytes.min(self.sent);
        let more = bytes.saturating_sub(self.seen);
        if more == 0 {
            return;
        }
        self.seen = bytes;
        let mut sent_at = None;
        while let Some((_, at)) = self.on_the_way.pop_front_if(|(end, _)| *end <= bytes) {
            sent_at = Some(at);
        }
        let Some(sent_at) = sent_at else { return };
        let took = (now - sent_at).max(0);
        let quickest = least(&mut self.took, now, took);
        self.lately.push_back((now, took));
        while self.lately.len() > LATELY
            || self
                .lately
                .front()
                .is_some_and(|(at, _)| now - at > LATELY_US)
        {
            self.lately.pop_front();
        }
        let lately = self.lately.iter().map(|(_, t)| *t).min();
        let waited = lately.unwrap_or(took) - quickest;

        if self.emptying {
            self.emptying = self.sent > self.seen;
            if !self.emptying {
                self.emptied = Some(now);
            }
            return;
        }
        let since = *self.emptied.get_or_insert(now);
        if now - since > EMPTY_EVERY_US {
            self.emptying = self.sent > self.seen;
            self.emptied = Some(now);
        }
        let more = more as f64;
        if self.opening {
            if waited < WAITS_US / 2 {
                self.size = (self.size + more).min(MOST);
                return;
            }
            self.opening = false;
        }
        if waited > 2 * WAITS_US {
            if now - self.cut > took {
                self.size = (self.size * 0.6).max(LEAST);
                self.cut = now;
            }
            return;
        }
        // By as much as it is away from what it may be, once in each round.
        let off = ((WAITS_US - waited) as f64 / WAITS_US as f64).max(-1.0);
        let step = off * more * f64::max(SMALLEST as f64 / 2.0, self.size / 8.0) / self.size;
        self.size = (self.size + step).clamp(LEAST, MOST);
    }

    /// How much is on its way now.
    pub fn on_the_way(&self) -> u64 {
        self.sent - self.seen
    }
}

/// What shares the line behind the pictures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Copied text and pictures, and screenshots: somebody waits for them.
    Copied,
    Printed,
    Files,
}

impl Kind {
    const ALL: [Self; 3] = [Self::Copied, Self::Printed, Self::Files];

    /// Its part of the line while the others want theirs as well.
    const fn weight(self) -> u64 {
        match self {
            Self::Copied => 4,
            Self::Printed => 2,
            Self::Files => 1,
        }
    }
}

/// Whose turn it is.
#[derive(Debug, Default)]
pub struct Turns {
    /// What each was sent, divided by its weight.
    used: [u64; 3],
    /// Where the line is: one that wants something again does not get what it
    /// did not ask for before.
    now: u64,
}

impl Turns {
    /// The next one of those that have something.
    pub fn next(&self, has: impl Fn(Kind) -> bool) -> Option<Kind> {
        let place = |k: &Kind| self.used[*k as usize].max(self.now);
        Kind::ALL.into_iter().filter(|k| has(*k)).min_by_key(place)
    }

    pub fn sent(&mut self, kind: Kind, bytes: u64) {
        let at = self.used[kind as usize].max(self.now);
        self.now = at;
        self.used[kind as usize] = at + bytes.max(1).div_ceil(kind.weight());
    }
}

/// Something that waits to be sent behind the pictures.
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Clipboard(ClipboardPart),
    Blob(BlobPart),
    /// Only from the device.
    Folder(Folder),
    Begin(FileBegin),
    Piece(FilePiece),
    End(FileEnd),
    AllSent(AllSent),
}

impl Item {
    fn kind(&self) -> Kind {
        match self {
            Self::Blob(b) if b.kind() == wire::remote::blob_part::Kind::Printed => Kind::Printed,
            Self::Clipboard(_) | Self::Blob(_) | Self::Folder(_) => Kind::Copied,
            _ => Kind::Files,
        }
    }

    fn bytes(&self) -> usize {
        match self {
            Self::Clipboard(p) => p.data.len(),
            Self::Blob(p) => p.data.len(),
            Self::Piece(p) => p.data.len(),
            _ => 0,
        }
    }

    /// The transfer it is a part of.
    fn transfer(&self) -> Option<u64> {
        match self {
            Self::Clipboard(_) | Self::Blob(_) | Self::Folder(_) => None,
            Self::Begin(b) => Some(b.transfer),
            Self::Piece(p) => Some(p.transfer),
            Self::End(e) => Some(e.transfer),
            Self::AllSent(a) => Some(a.transfer),
        }
    }

    /// Takes so many bytes from its beginning; what is left stays.
    fn split(&mut self, most: usize) -> Self {
        let mut first = self.clone();
        match (&mut first, self) {
            (Self::Clipboard(a), Self::Clipboard(b)) => {
                a.data = b.data.split_to(most);
                b.offset += u32::try_from(most).unwrap_or(u32::MAX);
            }
            (Self::Blob(a), Self::Blob(b)) => {
                a.data = b.data.split_to(most);
                b.offset += most as u64;
            }
            (Self::Piece(a), Self::Piece(b)) => {
                a.data = b.data.split_to(most);
                b.offset += most as u64;
            }
            _ => {}
        }
        first
    }

    /// As one of the viewer's messages.
    pub fn from_viewer(self) -> ViewerMessage {
        match self {
            Self::Clipboard(p) => p.into(),
            Self::Blob(p) => p.into(),
            Self::Begin(p) => p.into(),
            Self::Piece(p) => p.into(),
            Self::End(p) => p.into(),
            Self::AllSent(p) => p.into(),
            // Which has none to show. Empty messages are ignored.
            Self::Folder(_) => ViewerMessage::default(),
        }
    }

    /// As one of the device's.
    pub fn from_device(self) -> DeviceMessage {
        match self {
            Self::Clipboard(p) => p.into(),
            Self::Blob(p) => p.into(),
            Self::Folder(p) => p.into(),
            Self::Begin(p) => p.into(),
            Self::Piece(p) => p.into(),
            Self::End(p) => p.into(),
            Self::AllSent(p) => p.into(),
        }
    }

    /// As the other side will count it.
    fn counts(&self) -> u64 {
        match self {
            Self::Clipboard(p) => p.data.len() as u64,
            Self::Blob(p) => p.data.len() as u64,
            Self::Piece(p) => p.data.len() as u64,
            other => other.clone().from_device().bulk_bytes(),
        }
    }

    /// Whether what comes before is of no use any more.
    fn is_the_first(&self) -> bool {
        match self {
            Self::Clipboard(p) => p.offset == 0,
            Self::Blob(p) => p.offset == 0,
            _ => false,
        }
    }
}

/// So much of files is read ahead.
const READ_AHEAD: usize = 2 << 20;

/// Who sends a transfer's files. A transfer keeps its number when it goes on
/// after a lost connection, but whoever sent it before must not send any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Turn(u64);

struct Lanes {
    /// By [`Kind`].
    lanes: [VecDeque<Item>; 3],
    /// Bytes in the lane of files.
    ahead: usize,
    /// Transfers whose files may wait in it, each with the turn it was begun in.
    transfers: Vec<(u64, Turn)>,
    begun: u64,
    window: Window,
    turns: Turns,
    /// Whether the other side says how much has come. One that does not is an
    /// older one, and is sent only what that knows, at once.
    counted: bool,
    joined: bool,
}

/// What one side has to send behind the pictures.
pub struct Behind {
    lanes: Mutex<Lanes>,
    room: Condvar,
    /// There may be something to send.
    wake: Box<dyn Fn() + Send + Sync>,
}

impl Behind {
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            lanes: Mutex::new(Lanes {
                lanes: Default::default(),
                ahead: 0,
                transfers: Vec::new(),
                begun: 0,
                window: Window::default(),
                turns: Turns::default(),
                counted: false,
                joined: false,
            }),
            room: Condvar::new(),
            wake: Box::new(wake),
        }
    }

    fn lanes(&self) -> MutexGuard<'_, Lanes> {
        self.lanes.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The two sides are joined anew: what was on its way is lost, and whoever
    /// sent it begins again.
    pub fn joined(&self) {
        let mut lanes = self.lanes();
        lanes.clear();
        lanes.window = Window::default();
        (lanes.joined, lanes.counted) = (true, false);
        drop(lanes);
        self.room.notify_all();
    }

    /// The other side says how much has come.
    pub fn counted(&self) {
        self.lanes().counted = true;
        (self.wake)();
    }

    /// The other side is gone.
    pub fn apart(&self) {
        let mut lanes = self.lanes();
        lanes.clear();
        lanes.joined = false;
        drop(lanes);
        self.room.notify_all();
    }

    /// Sends all of these. Something that was copied takes the place of what
    /// waits of what was copied before.
    pub fn send(&self, items: impl IntoIterator<Item = Item>) {
        let mut lanes = self.lanes();
        if !lanes.joined {
            return;
        }
        for item in items {
            let lane = &mut lanes.lanes[item.kind() as usize];
            if item.is_the_first() {
                lane.retain(|waiting| !item.takes_the_place_of(waiting));
            }
            lane.push_back(item);
        }
        drop(lanes);
        (self.wake)();
    }

    /// Files of this transfer may be sent from now on, by whoever has this turn
    /// and by nobody who had one before.
    pub fn begin(&self, transfer: u64) -> Turn {
        let mut lanes = self.lanes();
        lanes.forget(transfer);
        lanes.begun += 1;
        let turn = Turn(lanes.begun);
        lanes.transfers.push((transfer, turn));
        turn
    }

    /// Nothing more of this transfer is, unless somebody else has begun it anew.
    pub fn forget(&self, transfer: u64, turn: Turn) {
        let mut lanes = self.lanes();
        if lanes.transfers.contains(&(transfer, turn)) {
            lanes.forget(transfer);
        }
        drop(lanes);
        self.room.notify_all();
    }

    /// Sends a part of a transfer's files, once there is room; `false` if the
    /// transfer is not to go on.
    pub fn send_file(&self, turn: Turn, item: Item) -> bool {
        let mut lanes = self.lanes();
        loop {
            let begun = |t: u64| lanes.joined && lanes.transfers.contains(&(t, turn));
            if !item.transfer().is_some_and(begun) {
                return false;
            }
            // Very small files have no bytes to speak of.
            if lanes.ahead < READ_AHEAD && lanes.lanes[Kind::Files as usize].len() < 4096 {
                break;
            }
            lanes = self.room.wait(lanes).unwrap_or_else(|p| p.into_inner());
        }
        lanes.ahead += item.bytes();
        lanes.lanes[Kind::Files as usize].push_back(item);
        drop(lanes);
        (self.wake)();
        true
    }

    /// The next to send now, if there is anything and room for it.
    pub fn next(&self, now: i64) -> Option<Item> {
        let mut lanes = self.lanes();
        let lanes = &mut *lanes;
        let kind = lanes.turns.next(|k| !lanes.lanes[k as usize].is_empty())?;
        let most = if lanes.counted {
            lanes.window.room()?
        } else {
            LARGEST
        };
        let lane = &mut lanes.lanes[kind as usize];
        let item = match lane.front_mut() {
            Some(item) if item.bytes() > most => item.split(most),
            _ => lane.pop_front()?,
        };
        let bytes = item.bytes();
        let counts = item.counts();
        lanes.turns.sent(kind, counts);
        // Also before it is known that somebody counts, who then began with
        // the first.
        lanes.window.sent(counts, now);
        if kind == Kind::Files {
            lanes.ahead -= bytes;
            self.room.notify_all();
        }
        Some(item)
    }

    /// So many bytes have come since the two were joined.
    pub fn seen(&self, bytes: u64, now: i64) {
        self.lanes().window.seen(bytes, now);
        (self.wake)();
    }
}

/// What has come from the other side, which is told how much that is. Shared by
/// whoever deals with it.
pub struct Taken {
    count: Mutex<Count>,
    wake: Box<dyn Fn() + Send + Sync>,
}

#[derive(Default)]
struct Count {
    /// How often the two were joined.
    round: u64,
    bytes: u64,
    said: u64,
}

/// For something that has come: it counts once this is dropped, however that
/// comes about.
pub struct Receipt {
    of: Arc<Taken>,
    round: u64,
    bytes: u64,
}

impl Taken {
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            count: Mutex::default(),
            wake: Box::new(wake),
        }
    }

    fn count(&self) -> MutexGuard<'_, Count> {
        self.count.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The two are joined anew, and count anew.
    pub fn joined(&self) {
        let mut count = self.count();
        *count = Count {
            round: count.round + 1,
            ..Count::default()
        };
    }

    pub fn receipt(self: &Arc<Self>, bytes: u64) -> Receipt {
        Receipt {
            of: self.clone(),
            round: self.count().round,
            bytes,
        }
    }

    /// What the other side is to be told, if that is something new.
    pub fn news(&self) -> Option<BulkSeen> {
        let mut count = self.count();
        let bytes = count.bytes;
        (std::mem::replace(&mut count.said, bytes) != bytes).then_some(BulkSeen { bytes })
    }
}

impl Drop for Receipt {
    fn drop(&mut self) {
        if self.bytes == 0 {
            return;
        }
        let mut count = self.of.count();
        // What came before the connection was lost counts for nothing.
        if count.round == self.round {
            count.bytes += self.bytes;
            drop(count);
            (self.of.wake)();
        }
    }
}

impl Lanes {
    fn forget(&mut self, transfer: u64) {
        self.transfers.retain(|(t, _)| *t != transfer);
        let files = &mut self.lanes[Kind::Files as usize];
        files.retain(|i| i.transfer() != Some(transfer));
        self.ahead = files.iter().map(Item::bytes).sum();
    }

    fn clear(&mut self) {
        self.lanes.iter_mut().for_each(VecDeque::clear);
        self.transfers.clear();
        self.ahead = 0;
    }
}

impl Item {
    /// Only what was copied last is of use.
    fn takes_the_place_of(&self, before: &Self) -> bool {
        use wire::remote::blob_part::Kind::ClipboardPicture;
        let copied = |i: &Self| match i {
            Self::Clipboard(_) => true,
            Self::Blob(b) => b.kind() == ClipboardPicture,
            _ => false,
        };
        copied(self) && copied(before)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn piece(transfer: u64, offset: u64, bytes: usize) -> Item {
        Item::Piece(FilePiece {
            transfer,
            index: 0,
            offset,
            data: vec![7; bytes].into(),
        })
    }

    fn text(offset: u32, bytes: usize) -> Item {
        Item::Clipboard(ClipboardPart {
            size: 100_000,
            offset,
            data: vec![b'a'; bytes].into(),
        })
    }

    #[test]
    fn pieces_are_cut_to_the_room_there_is_and_stay_in_order() {
        let behind = Behind::new(|| {});
        behind.joined();
        behind.counted();
        let turn = behind.begin(1);
        assert!(!behind.send_file(turn, piece(2, 0, 10)), "it was not begun");
        for i in 0..40 {
            assert!(behind.send_file(turn, piece(1, i * 32_768, 32_768)));
        }
        let (mut offset, mut now) = (0, 0);
        while offset < 40 * 32_768 {
            now += 100;
            match behind.next(now) {
                Some(Item::Piece(p)) => {
                    assert_eq!(p.offset, offset);
                    offset += p.data.len() as u64;
                }
                Some(other) => panic!("{other:?}"),
                // Only so much is on its way.
                None => behind.seen(offset, now),
            }
        }
        assert_eq!(behind.next(now + 100), None);
    }

    #[test]
    fn whoever_sent_it_before_a_lost_connection_sends_no_more() {
        let behind = Behind::new(|| {});
        behind.joined();
        let before = behind.begin(1);
        assert!(behind.send_file(before, piece(1, 0, 10)));
        behind.apart();
        behind.joined();
        assert!(!behind.send_file(before, piece(1, 10, 10)));
        // It goes on, with the number it had.
        let now = behind.begin(1);
        assert!(
            !behind.send_file(before, piece(1, 10, 10)),
            "it is too late"
        );
        assert!(behind.send_file(now, piece(1, 5, 10)));
        behind.forget(1, before);
        assert!(behind.send_file(now, piece(1, 15, 10)));
        assert_eq!(behind.next(0), Some(piece(1, 5, 10)));
        assert_eq!(behind.next(0), Some(piece(1, 15, 10)));
        assert_eq!(behind.next(0), None);
    }

    #[test]
    fn what_is_copied_takes_the_place_of_what_was() {
        let behind = Behind::new(|| {});
        behind.send([text(0, 10)]);
        assert_eq!(behind.next(0), None, "nobody is there");
        behind.joined();
        behind.send([text(0, 10), text(10, 10)]);
        // One part at a time as well.
        behind.send([text(0, 5)]);
        behind.send([text(5, 5)]);
        assert_eq!(behind.next(0), Some(text(0, 5)));
        assert_eq!(behind.next(0), Some(text(5, 5)));
        assert_eq!(behind.next(0), None);
    }

    #[test]
    fn everything_that_came_counts_once_it_is_dealt_with() {
        let taken = Arc::new(Taken::new(|| {}));
        let before = taken.receipt(5);
        taken.joined();
        let (a, b) = (taken.receipt(10), taken.receipt(20));
        assert_eq!(taken.news(), None);
        drop(before);
        assert_eq!(taken.news(), None);
        drop(b);
        assert_eq!(taken.news(), Some(BulkSeen { bytes: 20 }));
        assert_eq!(taken.news(), None);
        drop(a);
        assert_eq!(taken.news(), Some(BulkSeen { bytes: 30 }));
    }

    #[test]
    fn whoever_reads_ahead_waits_and_is_let_go() {
        use std::{sync::Arc, thread};
        let behind = Arc::new(Behind::new(|| {}));
        behind.joined();
        let turn = behind.begin(1);
        let reader = {
            let behind = behind.clone();
            thread::spawn(move || {
                (0..)
                    .take_while(|i| behind.send_file(turn, piece(1, i * 65_536, 65_536)))
                    .count()
            })
        };
        while behind.lanes().ahead < READ_AHEAD {
            thread::yield_now();
        }
        behind.forget(1, turn);
        assert_eq!(reader.join().unwrap(), READ_AHEAD / 65_536);
        assert_eq!(behind.next(0), None);
    }

    /// A line that carries so many bytes a millisecond, there and back in
    /// `way`, for so long; pictures of so many bytes are on it 60 times a
    /// second. How many bytes came, and how long pictures waited in the worst
    /// case after the first second.
    fn line(per_ms: u64, way: i64, picture: u64, lasts: i64) -> (u64, i64) {
        uneven(per_ms, way, picture, lasts, 0)
    }

    /// The same, but each is up to so much later by chance.
    fn uneven(per_ms: u64, way: i64, picture: u64, lasts: i64, later: u64) -> (u64, i64) {
        let mut chance = 1u64;
        let mut window = Window::default();
        // When the line is free, and what comes when.
        let (mut free, mut coming) = (0i64, VecDeque::new());
        let (mut total, mut worst) = (0, 0);
        let takes = |bytes: u64| (bytes * 1000 / per_ms).cast_signed();
        for now in (0..lasts).step_by(100) {
            if picture > 0 && now % 16_600 == 0 {
                if now > 1_000_000 {
                    worst = worst.max(free - now);
                }
                free = free.max(now) + takes(picture);
            }
            while let Some((bytes, _)) = coming.pop_front_if(|(_, at)| *at <= now) {
                total = bytes;
                window.seen(bytes, now);
            }
            while let Some(piece) = window.room() {
                let piece = piece as u64;
                window.sent(piece, now);
                free = free.max(now) + takes(piece);
                chance = chance
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1);
                let late = ((chance >> 33) % (later + 1)).cast_signed();
                // Nothing overtakes what was sent before.
                let last = coming.back().map_or(0, |(_, at)| *at);
                coming.push_back((window.sent, (free + way + late).max(last)));
            }
        }
        (total, worst)
    }

    #[test]
    fn it_uses_the_line_and_hardly_waits_on_it() {
        // 10 Mbit/s, 100 Mbit/s and 1 Gbit/s, near and far.
        for per_ms in [1_250, 12_500, 125_000] {
            for way in [1_000, 20_000, 60_000] {
                let (came, _) = line(per_ms, way, 0, 10_000_000);
                let could = per_ms * 10_000;
                assert!(came * 100 > could * 70, "{per_ms} {way}: {came} of {could}");
            }
        }
    }

    #[test]
    fn a_line_that_is_uneven_is_used_as_well() {
        for later in [5_000, 15_000] {
            let (came, _) = uneven(12_500, 5_000, 0, 10_000_000, later);
            let could = 12_500 * 10_000;
            assert!(came * 100 > could * 30, "{later}: {came} of {could}");
        }
    }

    #[test]
    fn pictures_do_not_wait_for_it() {
        // On the slowest of these a single small piece takes 3 ms.
        for (per_ms, most) in [(1_250, 18_000), (12_500, 9_000), (125_000, 9_000)] {
            // Pictures that take half of the line.
            let picture = per_ms * 8;
            let (came, worst) = line(per_ms, 5_000, picture, 10_000_000);
            assert!(worst < most, "{per_ms}: a picture waited {worst} us");
            let left = per_ms * 5_000;
            assert!(came * 100 > left * 40, "{per_ms}: {came} of {left}");
        }
    }

    #[test]
    fn it_goes_on_however_little_there_is_room_for() {
        // 1 Mbit/s, of which pictures take nearly all.
        let (came, _) = line(125, 10_000, 1_900, 20_000_000);
        assert!(came > 10_000, "{came}");
    }

    #[test]
    fn nobody_has_what_was_not_sent() {
        let mut window = Window::default();
        window.sent(1000, 0);
        window.seen(u64::MAX, 10);
        assert_eq!(window.on_the_way(), 0);
        window.seen(5, 20);
        window.sent(10, 30);
        assert_eq!(window.on_the_way(), 10);
    }

    #[test]
    fn the_line_is_shared_by_weight() {
        let mut turns = Turns::default();
        // Files alone for a while: that is not held against them later.
        for _ in 0..1000 {
            assert_eq!(turns.next(|k| k == Kind::Files), Some(Kind::Files));
            turns.sent(Kind::Files, 1000);
        }
        let mut sent = [0u64; 3];
        for _ in 0..700 {
            let kind = turns.next(|_| true).unwrap_or(Kind::Files);
            turns.sent(kind, 1000);
            sent[kind as usize] += 1;
        }
        for (sent, expected) in sent.into_iter().zip([400, 200, 100]) {
            assert!(sent.abs_diff(expected) < 5, "{sent} of {expected}");
        }
        assert_eq!(turns.next(|_| false), None);
    }
}
