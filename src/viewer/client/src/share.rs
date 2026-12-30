// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Showing something of this computer at the device: captured and encoded
//! here, as the device does with its own screen, and sent when there is no
//! input to send.

use std::{
    collections::VecDeque,
    fmt,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread,
    time::Duration,
};

use capture::{Device, Picture, Source};
use session::{
    frames::Frame,
    rate::{Pace, Rate, Target},
    timing::now_us,
};
use tokio::sync::{Notify, mpsc};
use video::{Encoder, Settings, tiles::TileEncoder};
use wire::remote::{
    Abilities, Codec, FrameTimes, ShareStarted, ShareStopped, ViewerMessage, viewer_message::Body,
};

use crate::Event;

/// The pictures of the device come first, and people read more than they
/// watch.
const MOST: Target = Target {
    bits_per_second: 12_000_000,
    frames_per_second: 30,
};
/// Wider pictures than this are half as large.
const WIDEST: u32 = 3840;
/// While nothing is waiting to be sent.
const LOOK_EVERY: Duration = Duration::from_millis(50);
/// While something is.
const LOOK_SOON: Duration = Duration::from_millis(2);
/// Before what changed its size is opened again.
const OPEN_AGAIN: Duration = Duration::from_millis(100);
/// What stands still is sent again, so often and so far apart, to be sharp.
const REFINE: u32 = 4;
const REFINE_EVERY_US: i64 = 120_000;

/// What is shown at the device. What it makes stays on the thread it is made
/// on.
pub trait Screen: Send + Sync {
    /// Opened again whenever it says that it is lost.
    fn open(&self) -> Result<Box<dyn Source>, capture::Error>;
    /// The best encoder of H.264 there is, except those that failed before.
    fn encoder(
        &self,
        settings: Settings,
        device: Option<&Device>,
        failed: &[String],
    ) -> Result<Box<dyn Encoder>, video::Error>;
}

/// Something to show, for [`crate::Command::Share`].
#[derive(Clone)]
pub struct Shows(pub Arc<dyn Screen>);

impl fmt::Debug for Shows {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Shows")
    }
}

#[derive(Default)]
struct State {
    /// Counts what was shown; what is shown now has this number.
    which: u64,
    on: bool,
    joined: bool,
    /// Counts connections: with each the device has to be told again.
    joins: u64,
    /// The device cannot decode H.264.
    no_h264: bool,
    key: bool,
    parts: VecDeque<ViewerMessage>,
    rate: Rate,
    number: u64,
}

#[derive(Default)]
struct Inner {
    state: Mutex<State>,
    /// It is joined, or over.
    changed: Condvar,
    /// There is something to send.
    more: Notify,
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn send(&self, state: &mut State, message: impl Into<ViewerMessage>) {
        state.parts.push_back(message.into());
        self.more.notify_one();
    }

    /// Whether anything was shown until now.
    fn stop(&self, state: &mut State) -> bool {
        state.parts.clear();
        self.changed.notify_all();
        std::mem::take(&mut state.on)
    }
}

/// What is shown at the device in a session: nothing, or one thing.
pub(crate) struct Outlet {
    inner: Arc<Inner>,
    tell: mpsc::UnboundedSender<Event>,
}

impl Drop for Outlet {
    fn drop(&mut self) {
        self.inner.stop(&mut self.inner.state());
    }
}

impl Outlet {
    pub fn new(tell: mpsc::UnboundedSender<Event>) -> Self {
        Self {
            inner: Arc::default(),
            tell,
        }
    }

    /// Shows this instead of what is shown now; `None`: nothing.
    pub fn show(&self, what: Option<Shows>) {
        let mut state = self.inner.state();
        let was_on = self.inner.stop(&mut state);
        let Some(Shows(screen)) = what else {
            if was_on {
                self.inner.send(&mut state, ShareStopped {});
            }
            return;
        };
        state.which += 1;
        state.on = true;
        state.rate = Rate::default();
        state.rate.limit(MOST);
        let worker = Worker {
            inner: self.inner.clone(),
            tell: self.tell.clone(),
            screen,
            which: state.which,
            first: state.joins,
        };
        thread::spawn(move || worker.run());
    }

    pub fn joined(&self) {
        let mut state = self.inner.state();
        state.joined = true;
        state.joins += 1;
        state.parts.clear();
        state.rate.reconnected();
        self.inner.changed.notify_all();
    }

    pub fn apart(&self) {
        let mut state = self.inner.state();
        state.joined = false;
        state.parts.clear();
    }

    pub fn able(&self, abilities: &Abilities) {
        let has = abilities.codecs().any(|c| c == Codec::H264);
        self.inner.state().no_h264 = !has;
    }

    /// The device shows this one, and all before it.
    pub fn seen(&self, number: u64) {
        self.inner.state().rate.arrived(number, now_us());
    }

    /// The device needs a whole picture. What was on its way may have gone to a
    /// helper that is no more, and is not waited for.
    pub fn key_frame(&self) {
        let mut state = self.inner.state();
        state.key = true;
        state.rate.reconnected();
    }

    /// The device does not show it any more.
    pub fn ended(&self, reason: String) {
        if self.inner.stop(&mut self.inner.state()) {
            let _ = self.tell.send(Event::ShareEnded(reason));
        }
    }

    /// The next to send. Nothing is lost if this is dropped.
    pub async fn next(&self) -> ViewerMessage {
        loop {
            if let Some(next) = self.inner.state().parts.pop_front() {
                return next;
            }
            self.inner.more.notified().await;
        }
    }
}

/// Captures, encodes and sends one thing, on a thread of its own.
struct Worker {
    inner: Arc<Inner>,
    tell: mpsc::UnboundedSender<Event>,
    screen: Arc<dyn Screen>,
    which: u64,
    /// The connection it began on.
    first: u64,
}

/// Why pictures end.
enum Over {
    /// It changed, or the connection did: from the start.
    Again,
    /// It is not to be shown any more.
    End,
    /// It cannot be shown, for this reason.
    Failed(String),
}

impl Worker {
    fn run(self) {
        let mut failed = Vec::new();
        while let Some(join) = self.joined() {
            match self.stream(join, &mut failed) {
                Over::Again => thread::sleep(OPEN_AGAIN),
                Over::End => return,
                Over::Failed(reason) => {
                    let mut state = self.inner.state();
                    if state.which == self.which && self.inner.stop(&mut state) {
                        self.inner.send(&mut state, ShareStopped {});
                        let _ = self.tell.send(Event::ShareEnded(reason));
                    }
                    return;
                }
            }
        }
    }

    fn is_on(&self, state: &State) -> bool {
        state.on && state.which == self.which
    }

    /// Waits until the device is there; which connection it is. `None` once it
    /// is over.
    fn joined(&self) -> Option<u64> {
        let mut state = self.inner.state();
        while self.is_on(&state) {
            if state.joined {
                return Some(state.joins);
            }
            let waited = self.inner.changed.wait(state);
            state = waited.unwrap_or_else(PoisonError::into_inner);
        }
        None
    }

    fn encoder(
        &self,
        settings: Settings,
        device: Option<&Device>,
        failed: &[String],
    ) -> Result<Box<dyn Encoder>, video::Error> {
        if !self.inner.state().no_h264
            && let Ok(encoder) = self.screen.encoder(settings, device, failed)
        {
            return Ok(encoder);
        }
        Ok(Box::new(TileEncoder::new(settings)?))
    }

    fn stream(&self, join: u64, failed: &mut Vec<String>) -> Over {
        let mut source = match self.screen.open() {
            Ok(source) => source,
            Err(capture::Error::Lost(_)) => return Over::Again,
            Err(capture::Error::Failed(reason)) => return Over::Failed(reason),
        };
        let (width, height) = source.size();
        let smaller = if width > WIDEST { 2 } else { 1 };
        let mut target = self.inner.state().rate.target();
        let settings = Settings {
            width: width / smaller,
            height: height / smaller,
            bits_per_second: target.bits_per_second,
            frames_per_second: target.frames_per_second,
        };
        // Smaller pictures are made in memory.
        let device = source.device().filter(|_| smaller == 1);
        let mut encoder = match self.encoder(settings, device.as_ref(), failed) {
            Ok(encoder) => encoder,
            Err(e) => return Over::Failed(e.to_string()),
        };
        {
            let mut state = self.inner.state();
            if !self.is_on(&state) {
                return Over::End;
            }
            let started = ShareStarted {
                codec: match encoder.codec() {
                    video::Codec::H264 => Codec::H264.into(),
                    video::Codec::Plain => Codec::Plain.into(),
                    video::Codec::Tiles => Codec::Tiles.into(),
                },
                width: settings.width,
                height: settings.height,
                again: join != self.first,
                ..ShareStarted::default()
            };
            self.inner.send(&mut state, started);
            state.key = true;
        }
        let is_own = encoder.codec() == video::Codec::Tiles;
        let mut pace = Pace::default();
        // The newest picture, and whether it has yet to be sent.
        let mut latest: Option<Picture> = None;
        let mut fresh = false;
        let mut refined = REFINE;
        let mut last_sent = 0;
        loop {
            let key = {
                let state = self.inner.state();
                if !self.is_on(&state) {
                    return Over::End;
                }
                if state.joins != join || !state.joined {
                    return Over::Again;
                }
                state.key
            };
            let waiting = latest.is_some() && (fresh || key);
            let change = match source.next(if waiting { LOOK_SOON } else { LOOK_EVERY }) {
                Ok(change) => change,
                Err(capture::Error::Lost(_)) => return Over::Again,
                Err(capture::Error::Failed(reason)) => return Over::Failed(reason),
            };
            if let Some(picture) = change.picture {
                latest = Some(picture);
                (fresh, refined) = (true, 0);
            }
            let Some(picture) = &latest else { continue };
            let now = now_us();
            let unfinished = encoder.unfinished().unwrap_or(refined < REFINE);
            let refine = unfinished && now - last_sent > REFINE_EVERY_US;
            if !(fresh || key || refine) || !pace.is_due(now) {
                continue;
            }
            let share = {
                let mut state = self.inner.state();
                if !state.rate.turn(0, now) {
                    state.rate.held_back(now);
                    continue;
                }
                state.rate.target()
            };
            if share != target {
                target = share;
                encoder.set_rate(target.bits_per_second, target.frames_per_second);
            }
            let small = (smaller > 1).then(|| picture.smaller(smaller));
            let picture = match &small {
                Some(Ok(small)) => small,
                None => picture,
                Some(Err(e)) => return Over::Failed(e.to_string()),
            };
            let Ok(packet) = encoder.encode(picture, key) else {
                failed.push(encoder.name());
                return Over::Again;
            };
            let bytes = packet.data.len();
            self.send(join, packet, key, picture);
            pace.sent(now, if is_own { bytes } else { 0 }, target);
            if !fresh {
                refined += 1;
            }
            (fresh, last_sent) = (false, now);
        }
    }

    fn send(&self, join: u64, packet: video::Packet, key: bool, picture: &Picture) {
        let mut state = self.inner.state();
        if !self.is_on(&state) || !state.joined || state.joins != join {
            return;
        }
        let (number, bytes, now) = (state.number + 1, packet.data.len(), now_us());
        let frame = Frame {
            display: 0,
            number,
            key: packet.key,
            data: packet.data.into(),
            times: FrameTimes {
                changed_us: picture.changed_us,
                captured_us: picture.captured_us,
                encoded_us: now,
                ..FrameTimes::default()
            },
        };
        let Some(parts) = frame.cut() else { return };
        state.number = number;
        state.key &= !key;
        state.rate.sent(number, 0, bytes, now);
        for part in parts {
            let body = Some(Body::SharePart(part));
            self.inner.send(&mut state, ViewerMessage { body });
        }
    }
}
