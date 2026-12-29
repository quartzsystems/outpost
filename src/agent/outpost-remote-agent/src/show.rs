// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Showing displays: exactly those the viewer looks at, each on a thread of
//! its own, and what becomes of them when the desktop changes.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use capture::{Change, Device, Display, Picture, Source, pattern::Pattern};
use session::{
    frames::Frame,
    rate::{Target, most},
    timing::now_us,
};
use video::{Encoder, Settings, tiles::TileEncoder};
use wire::remote::{
    Codec, CursorMoved, CursorShape, Displays, FrameTimes, Notice, Quality, ScreenshotWanted, Side,
    StartStream, StreamStarted, Usage,
};

use crate::{
    glance,
    kit::Kit,
    outgoing::Outgoing,
    shots::{self, Shots, Tell},
};

/// How often the desktop is looked at for displays that come, go or change.
const DESKTOP_EVERY: Duration = Duration::from_millis(250);
/// While nothing is waiting to be sent.
const LOOK_EVERY: Duration = Duration::from_millis(50);
/// While something is.
const LOOK_SOON: Duration = Duration::from_millis(2);
/// Before a screen that cannot be captured is tried again.
const OPEN_AGAIN: Duration = Duration::from_millis(100);
/// When the screen stands still its last picture is sent again, so often and
/// so far apart, to be as sharp as it can be.
const REFINE: u32 = 4;
const REFINE_EVERY_US: i64 = 120_000;
const USAGE_EVERY: Duration = Duration::from_secs(1);
/// Of low quality, wider pictures than this are half as large.
const WIDEST_LOW: u32 = 1280;

pub enum Order {
    /// All that the viewer wants to see. What is shown already goes on.
    Start(StartStream),
    /// Of this display; 0: of all.
    KeyFrame(u32),
    Screenshot(ScreenshotWanted),
    /// The screenshot of this number was, or cannot be.
    Taken(u32),
    /// Nobody is watching for now.
    Pause,
    /// A display was lost: the desktop has probably changed.
    Look,
    End,
}

/// Where each display begins on the desktop; 0 is the primary one.
#[derive(Default)]
pub struct Origins(Mutex<HashMap<u32, (i32, i32)>>);

impl Origins {
    fn set(&self, displays: &[Display]) {
        let mut origins = self.0.lock().unwrap_or_else(|p| p.into_inner());
        origins.clear();
        for d in displays {
            origins.insert(d.id, (d.x, d.y));
            if d.primary {
                origins.insert(0, (d.x, d.y));
            }
        }
    }

    /// The place on the desktop. `None` for a display that is not there.
    pub fn place(&self, display: u32, x: u32, y: u32) -> Option<(i32, i32)> {
        let origins = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let (left, top) = origins.get(&display)?;
        Some((left.checked_add_unsigned(x)?, top.checked_add_unsigned(y)?))
    }
}

/// What people are told of once, not each time it happens again.
#[derive(Default)]
struct Trouble(Option<String>);

impl Trouble {
    fn say(&mut self, out: &Outgoing, reason: String) {
        tracing::warn!(reason, "the screen cannot be shown");
        if self.0.as_ref() != Some(&reason) {
            out.now(Notice {
                text: format!("The screen cannot be shown: {reason}."),
            });
            self.0 = Some(reason);
        }
    }
}

/// One display that is shown, or glanced at. Its thread ends when `tell` is
/// dropped.
struct Running {
    display: Display,
    tell: mpsc::Sender<Tell>,
    thread: JoinHandle<()>,
}

/// Decides which displays are shown.
pub struct Director {
    kit: Arc<dyn Kit>,
    out: Arc<Outgoing>,
    origins: Arc<Origins>,
    again: mpsc::Sender<Order>,
    displays: Vec<Display>,
    running: HashMap<u32, Running>,
    /// Those that are not, while the viewer wants small pictures of them, or a
    /// screenshot.
    glances: HashMap<u32, Running>,
    shots: Shots,
    /// Whether small pictures were wanted the last time.
    previews: bool,
    trouble: Trouble,
}

impl Director {
    pub fn new(
        kit: Arc<dyn Kit>,
        out: Arc<Outgoing>,
        origins: Arc<Origins>,
        again: mpsc::Sender<Order>,
    ) -> Self {
        Self {
            kit,
            out,
            origins,
            again,
            displays: Vec::new(),
            running: HashMap::new(),
            glances: HashMap::new(),
            shots: Shots::default(),
            previews: false,
            trouble: Trouble::default(),
        }
    }

    /// Works until it is told to end.
    pub fn run(mut self, orders: &mpsc::Receiver<Order>) {
        let mut wanted: Option<StartStream> = None;
        let mut usage = Usages::default();
        loop {
            let order = if wanted.is_some() {
                match orders.recv_timeout(DESKTOP_EVERY) {
                    Ok(order) => order,
                    Err(mpsc::RecvTimeoutError::Timeout) => Order::Look,
                    Err(mpsc::RecvTimeoutError::Disconnected) => Order::End,
                }
            } else {
                orders.recv().unwrap_or(Order::End)
            };
            match order {
                Order::Start(start) => {
                    // Another way of showing them, so all begin anew.
                    if wanted.as_ref().is_some_and(|w| manner(w) != manner(&start)) {
                        self.stop(|_| true);
                    }
                    self.out.limit(most(start.quality()));
                    self.arrange(&start);
                    wanted = Some(start);
                }
                Order::Look => {
                    self.shots.look(&self.out);
                    if let Some(start) = &wanted {
                        self.arrange(start);
                    }
                }
                Order::KeyFrame(display) => {
                    for (id, running) in &self.running {
                        if display == 0 || display == *id {
                            let _ = running.tell.send(Tell::KeyFrame);
                        }
                    }
                }
                Order::Screenshot(shot) => {
                    if let Some(start) = &wanted {
                        let (display, number) = (shot.display, shot.number);
                        self.shots.add(shot);
                        let shown = self.running.get(&display);
                        match shown.or_else(|| self.glances.get(&display)) {
                            Some(running) => {
                                let _ = running.tell.send(Tell::Shot(number));
                            }
                            // For just that.
                            None => self.arrange(start),
                        }
                    }
                }
                Order::Taken(number) => self.shots.taken(number),
                Order::Pause => {
                    self.stop(|_| true);
                    self.shots.clear();
                    self.out.clear();
                    // Whoever comes back has to be told again.
                    self.displays.clear();
                    wanted = None;
                }
                Order::End => {
                    self.stop(|_| true);
                    return;
                }
            }
            if wanted.is_some()
                && let Some(usage) = usage.look()
            {
                self.out.now(usage);
            }
        }
    }

    /// Ends those, and waits until they have.
    fn stop(&mut self, which: impl Fn(&Display) -> bool) {
        let ending = self.running.extract_if(|_, r| which(&r.display));
        let ending: Vec<Running> = ending.map(|(_, r)| r).collect();
        end_glances(&mut self.glances, |r| which(&r.display));
        // All are told before any is waited for.
        let ending: Vec<_> = ending.into_iter().map(|r| (r.display, r.thread)).collect();
        for (display, thread) in ending {
            let _ = thread.join();
            self.out.forget(display.id);
        }
    }

    /// Has just those displays shown that are wanted and there.
    fn arrange(&mut self, start: &StartStream) {
        let now = if start.pattern {
            Ok(vec![
                Pattern::new(start.pattern_width, start.pattern_height).display(),
            ])
        } else {
            self.kit.displays()
        };
        match now {
            Ok(now) => {
                self.trouble = Trouble::default();
                if now != self.displays {
                    // Those that changed begin anew, as they are now.
                    self.stop(|d| !now.iter().any(|n| same(n, d)));
                    self.origins.set(&now);
                    self.out.now(Displays {
                        displays: now.iter().map(described).collect(),
                    });
                    self.displays = now;
                }
            }
            // While the desktop changes hands nobody can say. What is shown
            // goes on.
            Err(e) if self.running.is_empty() => self.trouble.say(&self.out, e.to_string()),
            Err(_) => {}
        }
        let shown: Vec<u32> = self
            .displays
            .iter()
            .filter(|d| wants(start, d))
            .map(|d| d.id)
            .collect();
        self.stop(|d| !shown.contains(&d.id));
        // A display is captured by one at a time: these make way first.
        let wanted = |id: &u32| start.previews || self.shots.of(*id).next().is_some();
        let glanced = |id: &u32| wanted(id) && !shown.contains(id);
        let previews = self.previews;
        self.previews = start.previews;
        end_glances(&mut self.glances, |r| {
            previews != start.previews || !glanced(&r.display.id)
        });
        for display in &self.displays {
            if !shown.contains(&display.id) || self.running.contains_key(&display.id) {
                continue;
            }
            let (tell, told) = self.told(display.id);
            let show = Show {
                kit: self.kit.clone(),
                out: self.out.clone(),
                again: self.again.clone(),
                told,
                display: display.clone(),
                start: start.clone(),
            };
            let running = Running {
                display: display.clone(),
                tell,
                thread: thread::spawn(move || show.run()),
            };
            self.running.insert(display.id, running);
        }
        for display in self.displays.iter().filter(|d| glanced(&d.id)) {
            if self.glances.contains_key(&display.id) {
                continue;
            }
            let (tell, told) = self.told(display.id);
            let glance = glance::Glance {
                kit: self.kit.clone(),
                out: self.out.clone(),
                again: self.again.clone(),
                told,
                id: display.id,
                previews: start.previews,
            };
            let running = Running {
                display: display.clone(),
                tell,
                thread: thread::spawn(move || glance.run()),
            };
            self.glances.insert(display.id, running);
        }
    }

    /// For a display's new thread, which has these screenshots to take.
    fn told(&self, display: u32) -> (mpsc::Sender<Tell>, mpsc::Receiver<Tell>) {
        let (tell, told) = mpsc::channel();
        for number in self.shots.of(display) {
            let _ = tell.send(Tell::Shot(number));
        }
        (tell, told)
    }
}

fn end_glances(glances: &mut HashMap<u32, Running>, which: impl Fn(&Running) -> bool) {
    let ending: Vec<Running> = glances
        .extract_if(|_, r| which(r))
        .map(|(_, r)| r)
        .collect();
    let ending: Vec<_> = ending.into_iter().map(|r| r.thread).collect();
    for thread in ending {
        let _ = thread.join();
    }
}

/// What all displays that are shown have in common.
fn manner(s: &StartStream) -> (bool, bool, u32, u32, bool, bool) {
    (
        // The others differ in their limits only.
        s.quality() == Quality::Low,
        s.pattern,
        s.pattern_width,
        s.pattern_height,
        s.software,
        takes_h264(s),
    )
}

fn takes_h264(s: &StartStream) -> bool {
    s.codecs.is_empty() || s.codecs().any(|c| c == Codec::H264)
}

fn wants(start: &StartStream, display: &Display) -> bool {
    if start.all {
        true
    } else if start.displays.is_empty() {
        display.id == start.display || start.display == 0 && display.primary
    } else {
        start.displays.contains(&display.id)
    }
}

/// Whether nothing has changed that matters to who shows it.
fn same(a: &Display, b: &Display) -> bool {
    (a.id, a.x, a.y, a.width, a.height) == (b.id, b.x, b.y, b.width, b.height)
}

/// Encoders that did not work.
#[derive(Default)]
struct Failed {
    names: Vec<String>,
    /// How often none of them did, shortly after each other, and when last.
    all: u32,
    at: Option<Instant>,
}

impl Failed {
    /// None of them works now: from the first again.
    fn none_works(&mut self) {
        if self.at.is_none_or(|at| at.elapsed() > ANOTHER_TIME) {
            self.all = 0;
        }
        self.names.clear();
        self.all += 1;
        self.at = Some(Instant::now());
    }
}

/// So often may none of a system's encoders work before they are given up.
const ALL_FAILED: u32 = 2;
/// What happened longer ago has nothing to do with it.
const ANOTHER_TIME: Duration = Duration::from_secs(10);

/// Screens are not in step with us: a little early will do.
const EARLY_US: i64 = 3_000;
/// Of our own codec, pictures may be ahead of the line by so much: by more
/// than the codec saves up, or it would go on spending what it takes for left
/// over, on a few fine pictures in place of many.
const AHEAD_US: i64 = (video::tiles::SAVED * 1_250_000.0) as i64;

/// When the next picture may be made, so that there are not more of them than
/// there may be, nor larger ones than the line is to carry.
#[derive(Default)]
struct Pace {
    due: i64,
    /// Until when the line is taken by what was sent.
    taken: i64,
}

impl Pace {
    fn is_due(&self, now: i64) -> bool {
        now >= self.due - EARLY_US && now >= self.taken - AHEAD_US
    }

    /// One was sent. `bytes` are 0 if its encoder keeps to the rate by itself.
    fn sent(&mut self, now: i64, bytes: usize, target: Target) {
        // On the average, and not from one to the next.
        let each = 1_000_000 / i64::from(target.frames_per_second.max(1));
        self.due = self.due.max(now - each) + each;
        let takes = bytes as i64 * 8_000_000 / i64::from(target.bits_per_second.max(1));
        self.taken = self.taken.max(now) + takes;
    }
}

/// Captures, encodes and sends one display.
struct Show {
    kit: Arc<dyn Kit>,
    out: Arc<Outgoing>,
    again: mpsc::Sender<Order>,
    told: mpsc::Receiver<Tell>,
    display: Display,
    start: StartStream,
}

/// Why a stream ended.
enum Over {
    /// The display changed, or the encoder failed: once more.
    Again(Option<String>),
    /// It is not to be shown any more.
    End,
}

impl Show {
    fn run(self) {
        // Encoders that did not work, and what was last complained of.
        let mut failed = Failed::default();
        let mut trouble = Trouble::default();
        let mut shots = Vec::new();
        loop {
            match self.stream(&mut failed, &mut trouble, &mut shots) {
                Over::End => return,
                Over::Again(None) => {}
                Over::Again(Some(reason)) => trouble.say(&self.out, reason),
            }
            // It may be gone, or another one now.
            let _ = self.again.send(Order::Look);
            thread::sleep(OPEN_AGAIN);
            if self.listen(&mut shots).is_none() {
                return;
            }
        }
    }

    /// Whether a key frame is wanted; `None` once it is over.
    fn listen(&self, shots: &mut Vec<u32>) -> Option<bool> {
        let mut key = false;
        loop {
            match self.told.try_recv() {
                Ok(Tell::KeyFrame) => key = true,
                Ok(Tell::Shot(number)) => shots.push(number),
                Err(mpsc::TryRecvError::Empty) => return Some(key),
                Err(mpsc::TryRecvError::Disconnected) => return None,
            }
        }
    }

    fn open(&self) -> Result<Box<dyn Source>, capture::Error> {
        if self.start.pattern {
            let (width, height) = (self.start.pattern_width, self.start.pattern_height);
            return Ok(Box::new(Pattern::new(width, height)));
        }
        self.kit.open(self.display.id)
    }

    /// Shows the display for as long as it stays as it is.
    fn stream(&self, failed: &mut Failed, trouble: &mut Trouble, shots: &mut Vec<u32>) -> Over {
        let id = self.display.id;
        let mut source = match self.open() {
            Ok(source) => source,
            Err(capture::Error::Lost(reason)) => {
                tracing::info!(reason, "the display is not there now");
                return Over::Again(None);
            }
            Err(capture::Error::Failed(reason)) => return Over::Again(Some(reason)),
        };
        let (width, height) = source.size();
        let low = self.start.quality() == Quality::Low;
        let smaller = if low && width > WIDEST_LOW { 2 } else { 1 };
        let (width, height) = (width / smaller, height / smaller);
        let mut target = self.out.target(id, now_us());
        let settings = Settings {
            width,
            height,
            bits_per_second: target.bits_per_second,
            frames_per_second: target.frames_per_second,
        };
        // Smaller pictures are made in memory.
        let device = source.device().filter(|_| smaller == 1);
        let (mut encoder, lacks) = match self.encoder(settings, device.as_ref(), failed) {
            Ok(found) => found,
            Err(e) => {
                // Perhaps the display was changing: from the first again.
                failed.none_works();
                return Over::Again(Some(e.to_string()));
            }
        };
        self.started(&*source, &*encoder, settings, lacks);

        let mut key = true;
        // The newest picture, and whether it has yet to be sent.
        let mut latest: Option<Picture> = None;
        let mut fresh = false;
        let mut dropped = 0;
        let mut refined = REFINE;
        let mut last_sent = 0;
        let mut pace = Pace::default();
        // Where our own codec cannot make pictures small enough, there are
        // fewer of them.
        let is_own = encoder.codec() == video::Codec::Tiles;
        loop {
            match self.listen(shots) {
                Some(wanted) => key |= wanted,
                None => return Over::End,
            }
            let waiting = latest.is_some() && (fresh || key);
            let change = match source.next(if waiting { LOOK_SOON } else { LOOK_EVERY }) {
                Ok(change) => change,
                Err(capture::Error::Lost(reason)) => {
                    tracing::info!(reason, "the display changed");
                    return Over::Again(None);
                }
                Err(capture::Error::Failed(reason)) => return Over::Again(Some(reason)),
            };
            if let Some(picture) = self.changed(change) {
                dropped += u64::from(fresh);
                latest = Some(picture);
                fresh = true;
                refined = 0;
            }
            let Some(picture) = &latest else { continue };
            for number in shots.drain(..) {
                shots::take(&self.out, &self.again, picture, number);
            }
            let now = now_us();
            let unfinished = encoder.unfinished().unwrap_or(refined < REFINE);
            let refine = unfinished && now - last_sent > REFINE_EVERY_US;
            if !(fresh || key || refine) {
                continue;
            }
            if !pace.is_due(now) {
                continue;
            }
            if !self.out.may_send(id, now) {
                continue;
            }
            let share = self.out.target(id, now);
            if share != target {
                target = share;
                encoder.set_rate(target.bits_per_second, target.frames_per_second);
            }
            let small = (smaller > 1).then(|| picture.smaller(smaller));
            let picture = match &small {
                Some(Ok(small)) => small,
                None => picture,
                Some(Err(e)) => return Over::Again(Some(e.to_string())),
            };
            let bytes = match self.send(picture, &mut *encoder, key, fresh, dropped) {
                Ok(bytes) => bytes,
                Err(e) => {
                    failed.names.push(encoder.name());
                    tracing::warn!(error = %e, encoder = encoder.name(), "an encoder failed");
                    return Over::Again(None);
                }
            };
            pace.sent(now, if is_own { bytes } else { 0 }, target);
            *trouble = Trouble::default();
            if !fresh {
                refined += 1;
            }
            (key, fresh, dropped, last_sent) = (false, false, 0, now);
        }
    }

    /// An encoder of H.264, or where that cannot be, Outpost's own, and who
    /// lacks the other.
    fn encoder(
        &self,
        settings: Settings,
        device: Option<&Device>,
        failed: &Failed,
    ) -> Result<(Box<dyn Encoder>, Side), video::Error> {
        let own = || TileEncoder::new(settings).map(|e| Box::new(e) as Box<dyn Encoder>);
        if !takes_h264(&self.start) {
            return Ok((own()?, Side::Viewer));
        }
        let software = self.start.software;
        match self.kit.encoder(settings, device, software, &failed.names) {
            Ok(encoder) => Ok((encoder, Side::Unspecified)),
            Err(_) if self.kit.has_no_encoder() => Ok((own()?, Side::Device)),
            Err(e) if failed.all >= ALL_FAILED => {
                tracing::warn!(error = %e, "no encoder of H.264 works");
                Ok((own()?, Side::Unspecified))
            }
            Err(e) => Err(e),
        }
    }

    /// Says what the next pictures are.
    fn started(&self, source: &dyn Source, encoder: &dyn Encoder, settings: Settings, lacks: Side) {
        let (width, height) = (settings.width, settings.height);
        self.out.after(StreamStarted {
            display: self.display.id,
            codec: match encoder.codec() {
                video::Codec::H264 => Codec::H264.into(),
                video::Codec::Plain => Codec::Plain.into(),
                video::Codec::Tiles => Codec::Tiles.into(),
            },
            width,
            height,
            encoder: encoder.name(),
            hardware: encoder.hardware(),
            capture: source.name().to_owned(),
            lacks_h264: lacks.into(),
        });
        tracing::info!(
            display = self.display.name,
            width,
            height,
            encoder = encoder.name(),
            capture = source.name(),
            "showing a display"
        );
    }

    /// Passes on what the cursor does; the new picture, if there is one.
    fn changed(&self, change: Change) -> Option<Picture> {
        let display = self.display.id;
        if let Some(s) = change.shape {
            self.out.now(CursorShape {
                display,
                width: s.width,
                height: s.height,
                hot_x: s.hot_x,
                hot_y: s.hot_y,
                rgba: s.rgba,
            });
        }
        if let Some(c) = change.cursor {
            self.out.now(CursorMoved {
                display,
                x: c.x,
                y: c.y,
                visible: c.visible,
            });
        }
        change.picture
    }

    /// How many bytes it was.
    fn send(
        &self,
        picture: &Picture,
        encoder: &mut dyn Encoder,
        key: bool,
        fresh: bool,
        dropped: u64,
    ) -> Result<usize, video::Error> {
        let packet = encoder.encode(picture, key)?;
        let bytes = packet.data.len();
        let frame = Frame {
            display: self.display.id,
            number: 0,
            key: packet.key,
            data: packet.data.into(),
            times: FrameTimes {
                // The same again says nothing about how long a change takes.
                changed_us: if fresh { picture.changed_us } else { 0 },
                captured_us: if fresh { picture.captured_us } else { 0 },
                encoded_us: now_us(),
                sent_us: 0,
                dropped: 0,
            },
        };
        self.out.frame(frame, dropped);
        Ok(bytes)
    }
}

fn described(d: &Display) -> wire::remote::Display {
    wire::remote::Display {
        id: d.id,
        name: d.name.clone(),
        x: d.x,
        y: d.y,
        width: d.width,
        height: d.height,
        primary: d.primary,
    }
}

/// How much this process uses, once a second.
#[derive(Default)]
struct Usages {
    last: Option<(Instant, Duration)>,
}

impl Usages {
    fn look(&mut self) -> Option<Usage> {
        if self.last.is_some_and(|(at, _)| at.elapsed() < USAGE_EVERY) {
            return None;
        }
        let used = service::usage::now()?;
        let now = Instant::now();
        let before = self.last.replace((now, used.cpu));
        let (at, cpu) = before?;
        Some(Usage {
            cpu_percent: used.cpu.saturating_sub(cpu).as_secs_f32()
                / now.duration_since(at).as_secs_f32()
                * 100.0,
            memory_bytes: used.memory,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How many pictures of this size go out in ten seconds of a screen that
    /// changes this often.
    fn in_ten_seconds(every_us: i64, bytes: usize, target: Target) -> i64 {
        let (mut pace, mut sent) = (Pace::default(), 0);
        let mut now = 1_000_000;
        while now < 11_000_000 {
            if pace.is_due(now) {
                pace.sent(now, bytes, target);
                sent += 1;
            }
            now += every_us;
        }
        sent
    }

    #[test]
    fn there_are_no_more_pictures_than_there_may_be() {
        for (quality, frames) in [
            (Quality::Low, 150),
            (Quality::Medium, 300),
            (Quality::High, 600),
        ] {
            // Screens of 60 Hz, a little more, and 144.
            for every in [16_667, 15_600, 6_944] {
                let sent = in_ten_seconds(every, 0, most(quality));
                assert!((frames - 4..=frames + 2).contains(&sent), "{sent}");
            }
        }
    }

    #[test]
    fn large_pictures_are_fewer() {
        for quality in [Quality::Low, Quality::Medium] {
            let most = most(quality);
            let bits = in_ten_seconds(16_667, 54_000, most) * 54_000 * 8;
            let may = i64::from(most.bits_per_second) * 10;
            // And what may be ahead.
            assert!((may * 95 / 100..may * 109 / 100).contains(&bits), "{bits}");
        }
    }
}
