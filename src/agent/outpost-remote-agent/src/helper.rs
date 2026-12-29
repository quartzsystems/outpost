// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The helper: it shows the viewer the screen, and does what the viewer's
//! mouse and keyboard do.
//!
//! One thread reads what the service says and acts on input at once, one
//! captures and encodes, and one writes, small things before pictures. When
//! the service is gone, so is the helper, and nothing it did stays behind.

use std::{
    collections::VecDeque,
    io::{Read, Write},
    process::ExitCode,
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicI64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use capture::{Change, Display, Picture, Source, pattern::Pattern};
use input::{Act, Button, Hands};
use session::{frames::Frame, rate::Rate, timing::now_us};
use video::{Encoder, Settings};
use wire::remote::{
    Codec, CursorMoved, CursorShape, DeviceMessage, Displays, FrameTimes, InputDone, InputTag,
    Notice, StartStream, StreamStarted, Usage, ViewerMessage, pointer_button, viewer_message::Body,
};

use crate::{kit::Kit, pipe};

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

/// `outpost-remote-agent helper SENT DROPPED`, as the service starts it.
pub fn main(arguments: &[String]) -> ExitCode {
    let number = |i: usize| arguments.get(i).and_then(|a| a.parse().ok()).unwrap_or(0);
    #[cfg(windows)]
    {
        let kit = Arc::new(crate::console::Screen::new());
        run(
            kit,
            std::io::stdin(),
            std::io::stdout(),
            number(0),
            number(1),
        );
        ExitCode::SUCCESS
    }
    #[cfg(not(windows))]
    {
        let _: (u64, u64) = (number(0), number(1));
        eprintln!("this system's screen cannot be shown yet");
        ExitCode::FAILURE
    }
}

/// What the thread that captures is told.
enum Order {
    Start(StartStream),
    KeyFrame,
    /// The viewer has this frame, since then.
    Seen(u64, i64),
    Pause,
}

/// Works until `from` ends.
pub fn run(
    kit: Arc<dyn Kit>,
    mut from: impl Read,
    to: impl Write + Send + 'static,
    sent: u64,
    dropped: u64,
) {
    let out = Arc::new(Outgoing::default());
    let writer = {
        let out = out.clone();
        thread::spawn(move || out.write_to(to))
    };
    let (order, orders) = mpsc::channel();
    let origin = Arc::new(Origin::default());
    let shower = {
        let (kit, out, origin) = (kit.clone(), out.clone(), origin.clone());
        thread::spawn(move || {
            Show {
                kit,
                orders,
                out,
                origin,
                number: sent,
                dropped,
            }
            .run();
        })
    };
    let mut hands = Hands::new(kit.input());
    let mut trouble: Option<String> = None;
    while let Ok(message) = pipe::read::<ViewerMessage>(&mut from) {
        let received_us = now_us();
        let told = match message.body {
            None => {
                hands.release();
                Some(Order::Pause)
            }
            Some(Body::StartStream(s)) => Some(Order::Start(s)),
            Some(Body::KeyFrameWanted(_)) => Some(Order::KeyFrame),
            Some(Body::FrameSeen(f)) => Some(Order::Seen(f.number, received_us)),
            Some(Body::ReleaseAll(_)) => {
                hands.release();
                None
            }
            Some(body) => {
                for (act, tag) in acts(&body, &origin) {
                    // Said once, not for every key.
                    match hands.act(act) {
                        Ok(()) => trouble = None,
                        Err(e) if trouble.as_ref() != Some(&e.0) => {
                            out.now(Notice {
                                text: format!("Input does not work: {e}."),
                            });
                            trouble = Some(e.0);
                        }
                        Err(_) => {}
                    }
                    if let Some(tag) = tag {
                        out.now(InputDone {
                            number: tag.number,
                            received_us,
                            done_us: now_us(),
                        });
                    }
                }
                None
            }
        };
        if let Some(told) = told
            && order.send(told).is_err()
        {
            break;
        }
    }
    drop(hands);
    drop(order);
    let _ = shower.join();
    out.end();
    let _ = writer.join();
}

/// Where the display that is shown begins on the desktop.
#[derive(Default)]
struct Origin(AtomicI64, AtomicI64);

impl Origin {
    fn set(&self, display: &Display) {
        self.0.store(display.x.into(), Ordering::Relaxed);
        self.1.store(display.y.into(), Ordering::Relaxed);
    }

    fn add(&self, x: u32, y: u32) -> Act {
        let sum = |a: &AtomicI64, b: u32| {
            i32::try_from(a.load(Ordering::Relaxed) + i64::from(b)).unwrap_or(0)
        };
        Act::Move {
            x: sum(&self.0, x),
            y: sum(&self.1, y),
        }
    }
}

/// What a message about input has the hands do; the last act has its tag.
fn acts(body: &Body, origin: &Origin) -> Vec<(Act, Option<InputTag>)> {
    match body {
        Body::PointerMoved(p) => vec![(origin.add(p.x, p.y), p.tag)],
        Body::PointerButton(p) => {
            let button = match p.button() {
                pointer_button::Button::Left => Button::Left,
                pointer_button::Button::Right => Button::Right,
                pointer_button::Button::Middle => Button::Middle,
                pointer_button::Button::Back => Button::Back,
                pointer_button::Button::Forward => Button::Forward,
                pointer_button::Button::Unspecified => return Vec::new(),
            };
            let act = Act::Button {
                button,
                down: p.down,
            };
            vec![(origin.add(p.x, p.y), None), (act, p.tag)]
        }
        Body::PointerWheel(w) => vec![(
            Act::Wheel {
                vertical: w.vertical,
                horizontal: w.horizontal,
            },
            w.tag,
        )],
        Body::KeyChanged(k) => match u16::try_from(k.scan_code) {
            Ok(code) if code > 0 => vec![(
                Act::Key {
                    code,
                    extended: k.extended,
                    down: k.down,
                },
                k.tag,
            )],
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// What is to be written: small things first.
#[derive(Default)]
struct Outgoing {
    waiting: Mutex<Waiting>,
    changed: Condvar,
}

#[derive(Default)]
struct Waiting {
    now: VecDeque<DeviceMessage>,
    parts: VecDeque<DeviceMessage>,
    ended: bool,
}

impl Outgoing {
    fn waiting(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn now(&self, message: impl Into<DeviceMessage>) {
        self.waiting().now.push_back(message.into());
        self.changed.notify_one();
    }

    /// In turn with the pictures.
    fn after(&self, message: impl Into<DeviceMessage>) {
        self.waiting().parts.push_back(message.into());
        self.changed.notify_one();
    }

    fn frame(&self, frame: Frame) {
        let Some(parts) = frame.cut() else { return };
        self.waiting().parts.extend(parts.map(Into::into));
        self.changed.notify_one();
    }

    /// Gives up what was not written yet.
    fn clear(&self) {
        self.waiting().parts.clear();
    }

    fn end(&self) {
        self.waiting().ended = true;
        self.changed.notify_one();
    }

    fn write_to(&self, mut to: impl Write) {
        loop {
            let message = {
                let mut waiting = self.waiting();
                loop {
                    let next = waiting.now.pop_front();
                    if let Some(next) = next.or_else(|| waiting.parts.pop_front()) {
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

/// Captures, encodes and sends one display.
struct Show {
    kit: Arc<dyn Kit>,
    orders: mpsc::Receiver<Order>,
    out: Arc<Outgoing>,
    origin: Arc<Origin>,
    /// The last frame's.
    number: u64,
    dropped: u64,
}

/// All displays there are, the one that is shown, and its pictures.
type Opened = (Vec<Display>, Display, Box<dyn Source>);

/// Why a stream ended.
enum Over {
    /// There is something else to show.
    Start(StartStream),
    /// The same again: the display changed, or the encoder failed.
    Again(Option<String>),
    Pause,
    /// The service is gone.
    End,
}

impl Show {
    fn run(mut self) {
        let mut wanted: Option<StartStream> = None;
        // Encoders that did not work, and what was last complained of.
        let mut failed = Vec::new();
        let mut trouble = None;
        let mut rate = Rate::default();
        loop {
            let Some(start) = wanted else {
                match self.orders.recv() {
                    Ok(Order::Start(start)) => {
                        wanted = Some(start);
                        rate.reconnected();
                    }
                    Ok(_) => {}
                    Err(_) => return,
                }
                continue;
            };
            match self.stream(&start, &mut rate, &mut failed, &mut trouble) {
                Over::Start(start) => {
                    self.out.clear();
                    rate.reconnected();
                    wanted = Some(start);
                }
                Over::Again(None) => {}
                Over::Again(Some(reason)) => {
                    tracing::warn!(reason, "the screen cannot be shown");
                    if trouble.as_ref() != Some(&reason) {
                        self.out.now(Notice {
                            text: format!("The screen cannot be shown: {reason}."),
                        });
                        trouble = Some(reason);
                    }
                    thread::sleep(OPEN_AGAIN);
                }
                Over::Pause => {
                    self.out.clear();
                    wanted = None;
                }
                Over::End => return,
            }
        }
    }

    fn open(&self, start: &StartStream) -> Result<Opened, String> {
        if start.pattern {
            let pattern = Pattern::new(start.pattern_width, start.pattern_height);
            let display = pattern.display();
            return Ok((vec![display.clone()], display, Box::new(pattern)));
        }
        let displays = self.kit.displays().map_err(|e| e.to_string())?;
        let display = displays
            .iter()
            .find(|d| d.id == start.display || start.display == 0 && d.primary)
            .or(displays.first())
            .cloned()
            .ok_or("there is no display")?;
        let source = self.kit.open(display.id).map_err(|e| e.to_string())?;
        Ok((displays, display, source))
    }

    /// Shows one display for as long as it stays as it is.
    fn stream(
        &mut self,
        start: &StartStream,
        rate: &mut Rate,
        failed: &mut Vec<String>,
        trouble: &mut Option<String>,
    ) -> Over {
        let (displays, display, mut source) = match self.open(start) {
            Ok(opened) => opened,
            Err(reason) => {
                // Orders are heard all the same.
                return match self.orders.try_recv() {
                    Ok(Order::Start(start)) => Over::Start(start),
                    Ok(Order::Pause) => Over::Pause,
                    Err(mpsc::TryRecvError::Disconnected) => Over::End,
                    _ => Over::Again(Some(reason)),
                };
            }
        };
        self.origin.set(&display);
        let (width, height) = source.size();
        let mut target = rate.target();
        let settings = Settings {
            width,
            height,
            bits_per_second: target.bits_per_second,
            frames_per_second: target.frames_per_second,
        };
        let mut encoder =
            match self
                .kit
                .encoder(settings, source.device().as_ref(), start.software, failed)
            {
                Ok(encoder) => encoder,
                Err(e) => {
                    // Perhaps the display was changing: from the first again.
                    failed.clear();
                    return Over::Again(Some(e.to_string()));
                }
            };
        self.out.after(Displays {
            displays: displays.iter().map(described).collect(),
        });
        self.out.after(StreamStarted {
            display: display.id,
            codec: match encoder.codec() {
                video::Codec::H264 => Codec::H264.into(),
                video::Codec::Plain => Codec::Plain.into(),
            },
            width,
            height,
            encoder: encoder.name(),
            hardware: encoder.hardware(),
            capture: source.name().to_owned(),
        });
        tracing::info!(
            width,
            height,
            encoder = encoder.name(),
            capture = source.name(),
            "showing a display"
        );

        let mut key = true;
        // The newest picture, and whether it has yet to be sent.
        let mut latest: Option<Picture> = None;
        let mut fresh = false;
        let mut refined = REFINE;
        let mut last_sent = 0;
        let mut usage = Usages::default();
        loop {
            loop {
                match self.orders.try_recv() {
                    Ok(Order::Start(start)) => return Over::Start(start),
                    Ok(Order::Pause) => return Over::Pause,
                    Ok(Order::KeyFrame) => key = true,
                    Ok(Order::Seen(number, at)) => rate.arrived(number, at),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => return Over::End,
                }
            }
            if let Some(usage) = usage.look() {
                self.out.now(usage);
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
            if let Some(picture) = self.changed(&display, change) {
                self.dropped += u64::from(fresh);
                latest = Some(picture);
                fresh = true;
                refined = 0;
            }
            let Some(picture) = &latest else { continue };
            let now = now_us();
            let refine = refined < REFINE && now - last_sent > REFINE_EVERY_US;
            if !(fresh || key || refine) {
                continue;
            }
            let pace = 1_000_000 / i64::from(target.frames_per_second);
            // Screens are not in step with us: a little early will do.
            if now - last_sent < pace - 3_000 {
                continue;
            }
            if !rate.may_send(now) {
                rate.held_back(now);
                continue;
            }
            if rate.target() != target {
                target = rate.target();
                encoder.set_rate(target.bits_per_second, target.frames_per_second);
            }
            if let Err(e) = self.send(&display, picture, &mut *encoder, key, fresh, rate) {
                failed.push(encoder.name());
                tracing::warn!(error = %e, encoder = encoder.name(), "an encoder failed");
                return Over::Again(None);
            }
            *trouble = None;
            if !fresh {
                refined += 1;
            }
            (key, fresh, last_sent) = (false, false, now);
        }
    }

    /// Passes on what the cursor does; the new picture, if there is one.
    fn changed(&self, display: &Display, change: Change) -> Option<Picture> {
        if let Some(s) = change.shape {
            self.out.now(CursorShape {
                display: display.id,
                width: s.width,
                height: s.height,
                hot_x: s.hot_x,
                hot_y: s.hot_y,
                rgba: s.rgba,
            });
        }
        if let Some(c) = change.cursor {
            self.out.now(CursorMoved {
                display: display.id,
                x: c.x,
                y: c.y,
                visible: c.visible,
            });
        }
        change.picture
    }

    fn send(
        &mut self,
        display: &Display,
        picture: &Picture,
        encoder: &mut dyn Encoder,
        key: bool,
        fresh: bool,
        rate: &mut Rate,
    ) -> Result<(), video::Error> {
        let packet = encoder.encode(picture, key)?;
        let encoded_us = now_us();
        self.number += 1;
        rate.sent(self.number, packet.data.len(), encoded_us);
        self.out.frame(Frame {
            display: display.id,
            number: self.number,
            key: packet.key,
            data: packet.data.into(),
            times: FrameTimes {
                // The same again says nothing about how long a change takes.
                changed_us: if fresh { picture.changed_us } else { 0 },
                captured_us: if fresh { picture.captured_us } else { 0 },
                encoded_us,
                sent_us: 0,
                dropped: self.dropped,
            },
        });
        Ok(())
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
