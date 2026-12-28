// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What a run prints, on its way from the script to the server.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard},
};

use link::{Outbox, Queues};
use wire::{LiveOutput, MAX_PART_BYTES, OUTPUT_KEPT_BYTES, RunOutput, record::Body};

/// Pieces are at most this long.
const PIECE: usize = 16 << 10;
/// When the server does not keep up, watchers see the latest of this much.
const LIVE: usize = 64 << 10;
/// The beginning and the end have at most this many pieces each: rows that
/// take turns at printing little make many.
const PIECES: usize = 4000;
/// Messages that wait for the connection. Beyond these, watchers wait.
const BUSY: usize = 50;

/// Makes text of what a program writes: UTF-8, with `\n` for every end of a
/// line and without zeros.
#[derive(Default)]
pub struct Decoder {
    /// The start of a character, or a `\r` that may be half an end of line.
    held: Vec<u8>,
    begun: bool,
}

impl Decoder {
    pub fn push(&mut self, bytes: &[u8]) -> String {
        self.held.extend_from_slice(bytes);
        let keep = if self.held.last() == Some(&b'\r') {
            1
        } else {
            unfinished(&self.held)
        };
        let rest = self.held.split_off(self.held.len() - keep);
        let whole = std::mem::replace(&mut self.held, rest);
        self.text(&whole)
    }

    pub fn finish(&mut self) -> String {
        let rest = std::mem::take(&mut self.held);
        self.text(&rest)
    }

    fn text(&mut self, bytes: &[u8]) -> String {
        let mut text = String::from_utf8_lossy(bytes)
            .replace("\r\n", "\n")
            .replace('\0', "");
        if !self.begun && !text.is_empty() {
            self.begun = true;
            if let Some(without) = text.strip_prefix('\u{feff}') {
                text = without.to_owned();
            }
        }
        text
    }
}

/// How many bytes at the end are the start of a character that goes on.
fn unfinished(bytes: &[u8]) -> usize {
    for n in 1..=bytes.len().min(3) {
        let end = &bytes[bytes.len() - n..];
        // Anything but the middle of a character.
        if end[0] & 0xc0 != 0x80 {
            let goes_on = std::str::from_utf8(end).is_err_and(|e| e.error_len().is_none());
            return if goes_on { n } else { 0 };
        }
    }
    0
}

#[derive(Debug, Clone)]
struct Piece {
    position: u64,
    row: String,
    text: String,
}

#[derive(Default)]
struct Pieces {
    pieces: VecDeque<Piece>,
    bytes: usize,
}

impl Pieces {
    /// Adds text that is at most [`PIECE`] long.
    fn push(&mut self, position: u64, row: &str, text: &str) {
        self.bytes += text.len();
        if let Some(last) = self.pieces.back_mut()
            && last.row == row
            && last.text.len() + text.len() <= PIECE
            && last.position + last.text.len() as u64 == position
        {
            last.text.push_str(text);
            return;
        }
        self.pieces.push_back(Piece {
            position,
            row: row.to_owned(),
            text: text.to_owned(),
        });
    }

    fn pop(&mut self) -> Option<Piece> {
        let piece = self.pieces.pop_front()?;
        self.bytes -= piece.text.len();
        Some(piece)
    }

    /// Drops the oldest as long as the rest is at least this much.
    fn trim(&mut self, to: usize) {
        while self
            .pieces
            .front()
            .is_some_and(|p| self.bytes - p.text.len() >= to || self.pieces.len() > PIECES)
        {
            self.pop();
        }
    }
}

/// A run's output: its beginning goes to the server as it is printed, its end
/// when the run ends, and all of it to whoever is watching.
#[derive(Clone)]
pub struct Printer(Arc<Mutex<Inner>>);

struct Inner {
    run: String,
    outbox: Outbox,
    queues: Queues,
    /// Bytes printed.
    position: u64,
    /// How much more belongs to the beginning; the rest is for the end.
    head_room: usize,
    head_pieces: usize,
    head: Pieces,
    tail: Pieces,
    watched: bool,
    live: Pieces,
}

impl Printer {
    pub fn new(run: &str, outbox: Outbox, queues: Queues, watched: bool) -> Self {
        Self(Arc::new(Mutex::new(Inner {
            run: run.to_owned(),
            outbox,
            queues,
            position: 0,
            head_room: OUTPUT_KEPT_BYTES,
            head_pieces: PIECES,
            head: Pieces::default(),
            tail: Pieces::default(),
            watched,
            live: Pieces::default(),
        })))
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn print(&self, row: &str, mut text: &str) {
        let mut inner = self.inner();
        while !text.is_empty() {
            let (piece, rest) = text.split_at(text.floor_char_boundary(PIECE));
            inner.print(row, piece);
            text = rest;
        }
    }

    pub fn bytes(&self) -> u64 {
        self.inner().position
    }

    /// Somebody begins to watch, or nobody does any longer.
    pub fn watch(&self, watched: bool) {
        let mut inner = self.inner();
        inner.watched = watched;
        inner.live = Pieces::default();
        if watched {
            // What the server does not have yet.
            let recent = if inner.tail.pieces.is_empty() {
                &inner.head
            } else {
                &inner.tail
            };
            let recent: Vec<Piece> = recent.pieces.iter().cloned().collect();
            for p in recent {
                inner.live.push(p.position, &p.row, &p.text);
            }
            inner.live.trim(MAX_PART_BYTES);
        }
    }

    /// Sends what is new to whoever is watching. Called many times a second.
    pub fn show(&self) {
        let mut inner = self.inner();
        if inner.live.pieces.is_empty() || inner.outbox.len() >= BUSY {
            return;
        }
        let mut pieces = Vec::new();
        let mut bytes = 0;
        while inner
            .live
            .pieces
            .front()
            .is_some_and(|p| bytes == 0 || bytes + p.text.len() <= MAX_PART_BYTES)
        {
            if let Some(p) = inner.live.pop() {
                bytes += p.text.len();
                pieces.push(inner.piece(p));
            }
        }
        inner.outbox.push(LiveOutput { pieces });
    }

    /// Keeps the beginning for the server. Called about every second.
    pub fn keep(&self) {
        self.inner().keep();
    }

    /// The run has ended: keeps the end of its output, too.
    pub fn finish(&self) {
        self.show();
        let mut inner = self.inner();
        inner.keep();
        let tail = std::mem::take(&mut inner.tail);
        inner.store(tail);
    }
}

impl Inner {
    fn piece(&self, p: Piece) -> RunOutput {
        RunOutput {
            run_id: self.run.clone(),
            position: p.position,
            row_id: p.row,
            text: p.text,
        }
    }

    fn print(&mut self, row: &str, text: &str) {
        let at = self.position;
        self.position += text.len() as u64;
        if self.watched {
            self.live.push(at, row, text);
            self.live.trim(LIVE);
        }
        let (first, rest) = text.split_at(text.floor_char_boundary(self.head_room));
        if !first.is_empty() {
            self.head.push(at, row, first);
            self.head_room -= first.len();
        }
        if !rest.is_empty() {
            // Not even a short one after it: the head has no gaps.
            self.head_room = 0;
            self.tail.push(at + first.len() as u64, row, rest);
            self.tail.trim(OUTPUT_KEPT_BYTES);
        }
        if self.head.bytes >= PIECE || self.head.pieces.len() >= self.head_pieces.min(500) {
            self.keep();
        }
    }

    fn keep(&mut self) {
        let head = std::mem::take(&mut self.head);
        self.head_pieces = self.head_pieces.saturating_sub(head.pieces.len());
        if self.head_pieces == 0 {
            self.head_room = 0;
        }
        self.store(head);
    }

    fn store(&self, pieces: Pieces) {
        let pieces = pieces.pieces.into_iter();
        self.queues
            .push_all(pieces.map(|p| Body::RunOutput(self.piece(p))).collect());
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn bytes_become_text_wherever_they_are_cut() {
        let bytes = "\u{feff}a\u{e9}\r\nb\r\r\n\u{1f600}\0c\rd".as_bytes();
        for size in 1..bytes.len() {
            let mut d = Decoder::default();
            let mut text: String = bytes.chunks(size).map(|c| d.push(c)).collect();
            text.push_str(&d.finish());
            assert_eq!(text, "a\u{e9}\nb\r\n\u{1f600}c\rd", "{size}");
        }
        let mut d = Decoder::default();
        assert_eq!(d.push(b"\xff\xfeok"), "\u{fffd}\u{fffd}ok");
        assert_eq!(d.push(b"\xe2\x82") + &d.finish(), "\u{fffd}");
    }

    #[test]
    fn the_beginning_and_the_end_are_kept_and_the_rest_is_a_gap() {
        let dir = tempfile::tempdir().unwrap();
        let (outbox, queues) = (Outbox::default(), Queues::open(dir.path()));
        let p = Printer::new("r", outbox.clone(), queues.clone(), false);
        let line = format!("{}\n", "\u{e9}".repeat(50));
        let lines = 3 * OUTPUT_KEPT_BYTES / line.len();
        for i in 0..lines {
            p.print(if i % 2 == 0 { "a" } else { "b" }, &line);
        }
        p.finish();
        assert_eq!(p.bytes(), (lines * line.len()) as u64);
        assert!(outbox.is_empty(), "nobody watches");
        // Each line is of another row than the last: there are too many.
        assert_eq!(queues.waiting()[1], 2 * PIECES);

        let queues = Queues::open(&dir.path().join("other"));
        let p = Printer::new("r", outbox.clone(), queues.clone(), false);
        for _ in 0..lines {
            p.print("a", &line);
        }
        p.finish();
        let texts: Vec<_> = queues
            .bodies()
            .into_iter()
            .filter_map(|b| match b {
                Body::RunOutput(o) => Some((o.position, o.text.len())),
                _ => None,
            })
            .collect();
        let gaps = texts
            .windows(2)
            .filter(|w| w[0].0 + w[0].1 as u64 != w[1].0)
            .count();
        assert_eq!(gaps, 1);
        let kept: usize = texts.iter().map(|t| t.1).sum();
        assert!(kept.abs_diff(2 * OUTPUT_KEPT_BYTES) < 2 * PIECE, "{kept}");
    }

    #[test]
    fn whoever_begins_to_watch_sees_the_latest() {
        let dir = tempfile::tempdir().unwrap();
        let (outbox, queues) = (Outbox::default(), Queues::open(dir.path()));
        let p = Printer::new("r", outbox.clone(), queues, false);
        p.print("", "early ");
        p.watch(true);
        p.print("", "late");
        p.show();
        assert_eq!(outbox.len(), 1);
        p.show();
        assert_eq!(outbox.len(), 1, "nothing new");
        // Far more than the connection takes: it does not pile up.
        for _ in 0..1000 {
            p.print("", &"x".repeat(PIECE));
            p.show();
        }
        assert!(outbox.len() <= BUSY);
        assert!(p.inner().live.bytes <= LIVE + PIECE);
        p.watch(false);
        assert!(p.inner().live.pieces.is_empty());
    }
}
