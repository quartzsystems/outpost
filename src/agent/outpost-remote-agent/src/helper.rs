// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The helper: it shows the viewer the screen, and does what the viewer's
//! mouse and keyboard do.
//!
//! One thread reads what the service says, one acts on input at once, one
//! decides which displays are shown, each of them has one that captures and
//! encodes, and one writes, small things before pictures. When the service is
//! gone, so is the helper, and nothing it did stays behind.

use std::{
    collections::VecDeque,
    io::{Read, Write},
    path::PathBuf,
    process::ExitCode,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use input::{Act, Button, Hands, below::Below, sign_in::sign_in};
use session::timing::now_us;
use wire::remote::{
    DropAsked, DropTarget, InputDone, InputTag, MAX_TYPED, Notice, RestoreToken, StoreCredentials,
    ViewerMessage, drop_target::Kind, pointer_button, viewer_message::Body,
};

use crate::{
    at_device::AtDevice,
    credentials::wipe,
    kit::{Kit, Told, abilities},
    outgoing::Outgoing,
    pipe,
    show::{Director, Order, Origins},
    shown::Shown,
    switches::Switches,
};

/// How often the switches are looked after.
const LOOK_EVERY: Duration = Duration::from_millis(250);
/// Text is typed so many characters at a time, this often.
const TYPE_EVERY: Duration = Duration::from_millis(10);
const TYPE_AT_ONCE: usize = 16;

/// Saying what a helper could do takes no longer than this.
#[cfg(target_os = "linux")]
const ABILITIES_WITHIN: Duration = Duration::from_secs(10);

/// Ctrl, Alt and Delete.
const ATTENTION: [(u16, bool); 3] = [(0x1d, false), (0x38, false), (0x53, true)];

/// `outpost-remote-agent helper SENT DROPPED`, as the service starts it, or
/// `outpost-remote-agent helper abilities`, which only says what one could do.
pub fn main(arguments: &[String]) -> ExitCode {
    #[cfg(not(target_os = "macos"))]
    let number = |i: usize| arguments.get(i).and_then(|a| a.parse().ok()).unwrap_or(0);
    #[cfg(target_os = "linux")]
    if arguments == ["abilities"] {
        return say_abilities(&*crate::console::kit());
    }
    #[cfg(target_os = "macos")]
    return crate::console::helper(arguments);
    #[cfg(not(target_os = "macos"))]
    {
        run(
            crate::console::kit(),
            std::io::stdin(),
            std::io::stdout(),
            number(0),
            number(1),
        );
        ExitCode::SUCCESS
    }
}

/// What it exits with if somebody at the device is asked first.
#[cfg(target_os = "linux")]
pub const ASKS: u8 = 3;

/// Says instead why the screen cannot be seen, and fails, where that is so.
#[cfg(target_os = "linux")]
fn say_abilities(kit: &dyn Kit) -> ExitCode {
    use wire::Message as _;

    // A desktop that hangs would keep whoever asks waiting.
    thread::spawn(|| {
        thread::sleep(ABILITIES_WITHIN);
        std::process::exit(1);
    });
    if let Some(why) = kit.cannot_show() {
        let _ = std::io::stdout().write_all(why.as_bytes());
        return ExitCode::FAILURE;
    }
    let said = wire::remote::Abilities {
        list: crate::kit::listed(kit),
        ..Default::default()
    };
    match std::io::stdout().write_all(&said.encode_to_vec()) {
        Ok(()) if kit.asks() => ExitCode::from(ASKS),
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

/// What the thread that acts is told.
pub enum Do {
    /// With when it was received.
    Message(ViewerMessage, i64),
    /// This cover of the screens is lost, for this reason.
    Uncovered(u64, String),
    End,
}

/// Works until `from` ends.
pub fn run(
    kit: Arc<dyn Kit>,
    mut from: impl Read,
    to: impl Write + Send + 'static,
    sent: u64,
    dropped: u64,
) {
    let out = Arc::new(Outgoing::new(sent, dropped));
    let writer = {
        let out = out.clone();
        thread::spawn(move || out.write_to(to))
    };
    // Asking the system takes a moment, and the picture does not wait for it.
    let (ask, asked) = mpsc::channel();
    let _ = ask.send(());
    kit.begin({
        let (ask, out) = (ask.clone(), out.clone());
        Box::new(move |told| match told {
            Told::Changed => {
                let _ = ask.send(());
            }
            Told::Token(token) => out.now(RestoreToken { token }),
        })
    });
    let teller = {
        let (kit, out) = (kit.clone(), out.clone());
        thread::spawn(move || {
            let mut said = None;
            while let Ok(()) = asked.recv() {
                let now = abilities(&*kit);
                if said.as_ref() != Some(&now) {
                    out.now(now.clone());
                    said = Some(now);
                }
            }
        })
    };
    let (order, orders) = mpsc::channel();
    let origins = Arc::new(Origins::default());
    let director = {
        let (kit, out) = (kit.clone(), out.clone());
        let director = Director::new(kit, out, origins.clone(), order.clone());
        thread::spawn(move || director.run(&orders))
    };
    let at_device = Arc::new(AtDevice::new(kit.clone(), out.clone()));
    let (act, acts) = mpsc::channel();
    let quiet = kit.clone();
    let actor = {
        let (out, order, again) = (out.clone(), order.clone(), act.clone());
        let at_device = at_device.clone();
        thread::spawn(move || {
            Actor {
                hands: Hands::new(kit.input()),
                kit: kit.clone(),
                shown: Shown::new(kit.clone(), out.clone()),
                switches: Switches::new(kit, out.clone(), again),
                out,
                order,
                ask,
                origins,
                trouble: None,
                typing: VecDeque::new(),
                typed: Instant::now(),
                keys: VecDeque::new(),
                looking: Arc::default(),
                at_device,
                covered: false,
            }
            .run(&acts);
        })
    };
    while let Ok(message) = pipe::read::<ViewerMessage>(&mut from) {
        // Whatever else is being done: somebody may be waiting for it.
        if let Some(Body::ToldAtDevice(told)) = message.body {
            at_device.hear(told);
            continue;
        }
        if act.send(Do::Message(message, now_us())).is_err() {
            break;
        }
    }
    let _ = act.send(Do::End);
    let _ = actor.join();
    drop(at_device);
    let _ = order.send(Order::End);
    let _ = director.join();
    // The kit has a way to ask the teller, which ends once nobody does.
    quiet.begin(Box::new(|_| {}));
    let _ = teller.join();
    out.end();
    let _ = writer.join();
}

/// Does what the viewer's mouse and keyboard do, and sets its switches. All on
/// one thread: only the one that blocks the device's own input may act.
struct Actor {
    kit: Arc<dyn Kit>,
    hands: Hands,
    switches: Switches,
    shown: Shown,
    out: Arc<Outgoing>,
    order: mpsc::Sender<Order>,
    /// Has the viewer told what this device can do, if that has changed.
    ask: mpsc::Sender<()>,
    origins: Arc<Origins>,
    /// What input last failed with.
    trouble: Option<String>,
    /// What is yet to be typed, and the keys that were pressed meanwhile:
    /// their turn is after it.
    typing: VecDeque<char>,
    typed: Instant,
    keys: VecDeque<(Body, i64)>,
    /// Somebody is being asked what is at a point.
    looking: Arc<AtomicBool>,
    at_device: Arc<AtDevice>,
    /// The banner is under what covers the screens.
    covered: bool,
}

impl Actor {
    fn run(mut self, told: &mpsc::Receiver<Do>) {
        let mut looked = Instant::now();
        loop {
            let wait = if self.typing.is_empty() {
                LOOK_EVERY
            } else {
                TYPE_EVERY
            };
            match told.recv_timeout(wait) {
                Ok(Do::Message(message, received_us)) => {
                    if !self.hear(message, received_us) {
                        return;
                    }
                }
                Ok(Do::Uncovered(which, reason)) => {
                    self.switches.uncovered(which, reason, &self.hands);
                }
                Ok(Do::End) | Err(mpsc::RecvTimeoutError::Disconnected) => return,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            let covers = self.switches.covers();
            if std::mem::replace(&mut self.covered, covers) != covers {
                self.at_device.rest(covers);
            }
            self.type_on();
            if looked.elapsed() >= LOOK_EVERY {
                looked = Instant::now();
                self.switches.look(&mut self.hands);
            }
        }
    }

    /// Types a little more of what is to be typed: programs that get all of it
    /// at once lose some.
    fn type_on(&mut self) {
        if self.typing.is_empty() || self.typed.elapsed() < TYPE_EVERY {
            return;
        }
        self.typed = Instant::now();
        let some = self.typing.len().min(TYPE_AT_ONCE);
        for c in self.typing.drain(..some).collect::<Vec<_>>() {
            self.done(Act::Type(c), None, 0);
        }
        if self.typing.is_empty() {
            for (body, received_us) in std::mem::take(&mut self.keys) {
                match body {
                    Body::ReleaseAll(_) => self.hands.release(),
                    body => self.act(&body, received_us),
                }
            }
        }
    }

    /// `false` once nobody shows anything any more.
    fn hear(&mut self, message: ViewerMessage, received_us: i64) -> bool {
        let told = match message.body {
            None => {
                self.typing.clear();
                self.keys.clear();
                self.hands.release();
                self.out.forget_copied();
                Order::Pause
            }
            Some(Body::StartStream(s)) => {
                self.switches.viewed(&self.hands, s.counts_bulk);
                let _ = self.ask.send(());
                Order::Start(s)
            }
            Some(Body::KeyFrameWanted(k)) => Order::KeyFrame(k.display),
            Some(Body::ScreenshotWanted(s)) => Order::Screenshot(s),
            Some(Body::FrameSeen(f)) => {
                self.out.seen(f.number, received_us);
                return true;
            }
            Some(Body::ReleaseAll(all)) => {
                if !self.typing.is_empty() {
                    // The keys that wait are let go of after their turn.
                    self.keys.push_back((Body::ReleaseAll(all), received_us));
                }
                self.hands.release();
                return true;
            }
            // Only where it is keys like others, see `Stage::attention_is_keys`.
            Some(Body::SecureAttention(_)) => {
                self.hands.release();
                for down in [true, false] {
                    for (code, extended) in ATTENTION {
                        let key = Act::Key {
                            code,
                            extended,
                            down,
                        };
                        self.done(key, None, 0);
                    }
                }
                return true;
            }
            // As above, see `Stage::lock_is_keys`.
            Some(Body::LockScreen(_)) => {
                self.hands.release();
                if let Err(reason) = self.kit.lock_screen() {
                    let text = format!("The screen was not locked: {reason}.");
                    self.out.now(Notice { text });
                }
                return true;
            }
            Some(Body::SetSwitch(set)) => {
                self.switches.set(set, &mut self.hands);
                return true;
            }
            Some(Body::ClipboardPart(part)) => {
                self.switches.copied(&part);
                return true;
            }
            Some(Body::BlobPart(part)) => {
                self.switches.copied_picture(part);
                return true;
            }
            Some(Body::TypeText(t)) => {
                // Not with whatever is held.
                self.hands.release();
                let text = t.text.replace("\r\n", "\n");
                self.typing.extend(text.chars().take(MAX_TYPED));
                return true;
            }
            Some(body @ (Body::ShareStarted(_) | Body::SharePart(_) | Body::ShareStopped(_))) => {
                self.shown.heard(body);
                return true;
            }
            Some(Body::DropAsked(asked)) => {
                self.look_below(&asked);
                return true;
            }
            Some(Body::SignIn(mut who)) => {
                self.sign_in(&who);
                wipe(&mut who);
                return true;
            }
            Some(body @ Body::KeyChanged(_)) if !self.typing.is_empty() => {
                tracing::debug!("a key waits until a text is typed");
                self.keys.push_back((body, received_us));
                return true;
            }
            Some(body) => {
                self.act(&body, received_us);
                return true;
            }
        };
        self.order.send(told).is_ok()
    }

    /// Types a name and a password where the screen asks for them. Whatever
    /// else is done meanwhile has its turn after it.
    fn sign_in(&mut self, who: &StoreCredentials) {
        let name = match who.domain.as_str() {
            "" => who.user.clone(),
            // It has its domain already.
            _ if who.user.contains(['\\', '@']) => who.user.clone(),
            domain => format!("{domain}\\{}", who.user),
        };
        let mut prompts = self.kit.prompts();
        let done = sign_in(&mut self.hands, &mut *prompts, &name, &who.password);
        if let Err(e) = done {
            let text = format!("The credentials were not sent: {e}.");
            self.out.now(Notice { text });
        }
    }

    /// Says where files go that are dropped there. On a thread of its own:
    /// other programs are asked, and one that does not answer holds up nothing
    /// but that.
    fn look_below(&self, asked: &DropAsked) {
        let request = asked.request;
        let nowhere = DropTarget {
            request,
            ..DropTarget::default()
        };
        let place = self.origins.place(asked.display, asked.x, asked.y);
        let looking = self.looking.clone();
        let (Some((x, y)), false) = (place, looking.swap(true, Ordering::AcqRel)) else {
            if place.is_none() {
                looking.store(false, Ordering::Release);
            }
            return self.out.now(nowhere);
        };
        let (kit, out) = (self.kit.clone(), self.out.clone());
        thread::spawn(move || {
            let (kind, folder) = match kit.below(x, y) {
                Below::Desktop(folder) => (Kind::Desktop, folder),
                Below::Folder(folder) => (Kind::Folder, folder),
                Below::Nowhere => (Kind::Nowhere, PathBuf::new()),
            };
            looking.store(false, Ordering::Release);
            // One with a name that is no text cannot be told of.
            out.now(match folder.into_os_string().into_string() {
                Ok(folder) => DropTarget {
                    request,
                    kind: kind.into(),
                    folder,
                },
                Err(_) => nowhere,
            });
        });
    }

    fn act(&mut self, body: &Body, received_us: i64) {
        for (act, tag) in acts(body, &self.origins) {
            self.done(act, tag, received_us);
        }
    }

    fn done(&mut self, act: Act, tag: Option<InputTag>, received_us: i64) {
        let key = match act {
            Act::Key { down, .. } => Some(down),
            _ => None,
        };
        let done = self.hands.act(act);
        // Never which one it is: passwords come this way.
        if let Some(down) = key {
            let (tag, error) = (tag.map(|t| t.number), done.as_ref().err());
            tracing::debug!(down, tag, ?error, "a key was given to the system");
        }
        let refused = done.is_err();
        // Said once, not for every key.
        match done {
            Ok(()) => self.trouble = None,
            Err(e) if self.trouble.as_ref() != Some(&e.0) => {
                self.out.now(Notice {
                    text: format!("Input does not work: {e}."),
                });
                self.trouble = Some(e.0);
            }
            Err(_) => {}
        }
        if let Some(tag) = tag {
            self.out.now(InputDone {
                number: tag.number,
                received_us,
                done_us: now_us(),
                refused,
            });
        }
    }
}

/// What a message about input has the hands do; the last act has its tag.
fn acts(body: &Body, origins: &Origins) -> Vec<(Act, Option<InputTag>)> {
    let to = |display, x, y| {
        let place = origins.place(display, x, y);
        place.map(|(x, y)| Act::Move { x, y })
    };
    match body {
        Body::PointerMoved(p) => {
            let moved = to(p.display, p.x, p.y);
            moved.map(|act| (act, p.tag)).into_iter().collect()
        }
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
            // One let go of is let go of wherever it is.
            let moved = to(p.display, p.x, p.y).map(|act| (act, None));
            if moved.is_none() && p.down {
                return Vec::new();
            }
            moved.into_iter().chain([(act, p.tag)]).collect()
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
