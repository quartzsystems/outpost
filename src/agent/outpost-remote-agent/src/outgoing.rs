// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What a helper sends: small things first, then the pictures of all displays
//! in the order they were made, then sound, and what was copied and screenshots when there
//! is nothing else. They share one line, and so one count and one rate.

use std::{
    collections::VecDeque,
    io::Write,
    sync::{Condvar, Mutex, MutexGuard},
};

use session::{
    blob::Blob,
    frames::Frame,
    rate::{Rate, Target},
};
use wire::remote::{DeviceMessage, SoundPart, blob_part::Kind, device_message::Body};

use crate::pipe;

/// So many pieces of sound wait for the pictures: 100 ms. Later than that they
/// are of no use.
const MOST_SOUND: usize = 5;
/// Below so many bits a second, sound is to take less.
const NARROW: u32 = 2_000_000;

pub struct Outgoing {
    waiting: Mutex<Waiting>,
    changed: Condvar,
}

struct Waiting {
    now: VecDeque<DeviceMessage>,
    parts: VecDeque<DeviceMessage>,
    sound: VecDeque<DeviceMessage>,
    behind: VecDeque<DeviceMessage>,
    rate: Rate,
    /// The last frame's number, and how many pictures were given up.
    number: u64,
    dropped: u64,
    ended: bool,
}

fn was_copied(message: &DeviceMessage) -> bool {
    match &message.body {
        Some(Body::ClipboardPart(_)) => true,
        Some(Body::BlobPart(part)) => part.kind() == Kind::ClipboardPicture,
        _ => false,
    }
}

impl Outgoing {
    /// Its frames are numbered on from `sent`, of which `dropped` were given
    /// up.
    pub fn new(sent: u64, dropped: u64) -> Self {
        Self {
            waiting: Mutex::new(Waiting {
                now: VecDeque::new(),
                parts: VecDeque::new(),
                sound: VecDeque::new(),
                behind: VecDeque::new(),
                rate: Rate::default(),
                number: sent,
                dropped,
                ended: false,
            }),
            changed: Condvar::new(),
        }
    }

    fn waiting(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Before any picture.
    pub fn now(&self, message: impl Into<DeviceMessage>) {
        self.waiting().now.push_back(message.into());
        self.changed.notify_one();
    }

    /// In turn with the pictures.
    pub fn after(&self, message: impl Into<DeviceMessage>) {
        self.waiting().parts.push_back(message.into());
        self.changed.notify_one();
    }

    /// Something was copied, which takes the place of what was before.
    pub fn text(&self, text: String) {
        self.copied(session::text::cut(text).map(Into::into));
    }

    /// Or a picture, as PNG.
    pub fn picture(&self, png: Vec<u8>) {
        let blob = Blob {
            kind: Kind::ClipboardPicture,
            data: png.into(),
            ..Blob::default()
        };
        self.copied(blob.cut().map(Into::into));
    }

    fn copied(&self, parts: impl Iterator<Item = DeviceMessage>) {
        let mut waiting = self.waiting();
        waiting.behind.retain(|m| !was_copied(m));
        waiting.behind.extend(parts);
        self.changed.notify_one();
    }

    /// When no picture waits. The oldest is left out rather than any of them
    /// delayed.
    pub fn sound(&self, part: SoundPart) {
        let mut waiting = self.waiting();
        waiting.sound.push_back(part.into());
        if waiting.sound.len() > MOST_SOUND {
            waiting.sound.pop_front();
        }
        self.changed.notify_one();
    }

    pub fn is_narrow(&self) -> bool {
        self.waiting().rate.target().bits_per_second < NARROW
    }

    /// When there is nothing else to send.
    pub fn behind(&self, blob: Blob) {
        self.waiting().behind.extend(blob.cut().map(Into::into));
        self.changed.notify_one();
    }

    /// What a display's pictures are to be encoded with now.
    pub fn target(&self, display: u32, now: i64) -> Target {
        self.waiting().rate.share(display, now)
    }

    /// Nothing is to go beyond this.
    pub fn limit(&self, most: Target) {
        self.waiting().rate.limit(most);
    }

    /// Whether a picture of this display is to be encoded now: it would be sent
    /// at once, and no other display has waited longer.
    pub fn may_send(&self, display: u32, now: i64) -> bool {
        let rate = &mut self.waiting().rate;
        let may = rate.turn(display, now);
        if !may {
            rate.held_back(now);
        }
        may
    }

    /// The viewer has this frame, and all before it.
    pub fn seen(&self, number: u64, now: i64) {
        self.waiting().rate.arrived(number, now);
    }

    /// Numbers a frame and sends it, after all others. Before it, so many
    /// pictures of its display were given up for newer ones.
    pub fn frame(&self, mut frame: Frame, dropped: u64) {
        let mut waiting = self.waiting();
        let waiting = &mut *waiting;
        waiting.dropped += dropped;
        frame.number = waiting.number + 1;
        frame.times.dropped = waiting.dropped;
        let (display, bytes, at) = (frame.display, frame.data.len(), frame.times.encoded_us);
        let Some(parts) = frame.cut() else { return };
        waiting.number += 1;
        waiting.rate.sent(waiting.number, display, bytes, at);
        waiting.parts.extend(parts.map(Into::into));
        self.changed.notify_one();
    }

    /// A display is not shown any more: what waits of it is of no use.
    pub fn forget(&self, display: u32) {
        let mut waiting = self.waiting();
        waiting.parts.retain(|m| match &m.body {
            Some(Body::FramePart(part)) => part.display != display,
            Some(Body::StreamStarted(started)) => started.display != display,
            _ => true,
        });
        waiting.rate.forget(display);
    }

    /// The viewer is gone, and what was copied before is not for one that comes
    /// back. Apart from [`Self::clear`], which has its turn only after the
    /// pictures have stopped: by then the viewer may be back, and something new
    /// copied.
    pub fn forget_copied(&self) {
        self.waiting().behind.retain(|m| !was_copied(m));
    }

    /// The viewer is gone, and with it all that was on its way there, but for
    /// what was copied.
    pub fn clear(&self) {
        let mut waiting = self.waiting();
        waiting.parts.clear();
        waiting.sound.clear();
        waiting.behind.retain(was_copied);
        waiting.rate.reconnected();
    }

    pub fn end(&self) {
        self.waiting().ended = true;
        self.changed.notify_one();
    }

    /// Writes until it has all been said, or nobody listens.
    pub fn write_to(&self, mut to: impl Write) {
        loop {
            let message = {
                let mut waiting = self.waiting();
                loop {
                    let next = waiting.now.pop_front();
                    let next = next.or_else(|| waiting.parts.pop_front());
                    let next = next.or_else(|| waiting.sound.pop_front());
                    if let Some(next) = next.or_else(|| waiting.behind.pop_front()) {
                        break next;
                    }
                    if waiting.ended {
                        return;
                    }
                    waiting = self
                        .changed
                        .wait(waiting)
                        .unwrap_or_else(|p| p.into_inner());
                }
            };
            if pipe::write(&mut to, &message).is_err() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn what_is_copied_once_the_viewer_is_back_is_not_lost() {
        let out = Outgoing::new(0, 0);
        let copied = || -> Vec<Vec<u8>> {
            let waiting = out.waiting();
            let parts = waiting.behind.iter().filter_map(|m| match &m.body {
                Some(Body::ClipboardPart(part)) => Some(part.data.to_vec()),
                _ => None,
            });
            parts.collect()
        };
        out.text("before".into());
        out.behind(Blob {
            kind: Kind::Screenshot,
            data: vec![1].into(),
            ..Blob::default()
        });
        out.forget_copied();
        assert!(copied().is_empty());
        out.text("after".into());
        out.clear();
        assert_eq!(copied(), [b"after"]);
        assert_eq!(out.waiting().behind.len(), 1);
    }
}
