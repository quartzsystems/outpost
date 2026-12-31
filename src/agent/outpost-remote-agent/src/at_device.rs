// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What the helper shows to whoever is at the device: the question before a
//! session, the banner while somebody is connected, and notices. It only shows
//! and passes on what is pressed: the service decides what that means.

use std::{
    sync::{
        Arc,
        mpsc::{self, RecvTimeoutError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use capture::panel::{Card, Place};
use wire::remote::{AtDeviceTold, Present, Question, ToldAtDevice, at_device_told, told_at_device};

use crate::{
    kit::{Kit, Showing},
    meeting::Meeting,
    outgoing::Outgoing,
};

/// How long a notice is there.
pub const NOTICE: Duration = Duration::from_secs(6);
/// What could not be shown is tried again after so long: the desktop may just
/// be changing.
const AGAIN: Duration = Duration::from_secs(1);

enum Do {
    Tell(told_at_device::What),
    /// Something else covers the screen now, or not any more.
    Rest(bool),
    End,
}

/// Shows it for as long as this is there.
pub struct AtDevice {
    tell: mpsc::Sender<Do>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for AtDevice {
    fn drop(&mut self) {
        let _ = self.tell.send(Do::End);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl AtDevice {
    pub fn new(kit: Arc<dyn Kit>, out: Arc<Outgoing>) -> Self {
        let (tell, told) = mpsc::channel();
        let thread = thread::spawn(move || {
            let mut shower = Shower {
                kit,
                out,
                question: None,
                banner: None,
                notice: None,
                meeting: None,
                rests: false,
            };
            loop {
                match told.recv_timeout(AGAIN) {
                    Ok(Do::Tell(what)) => shower.hear(what),
                    Ok(Do::Rest(rests)) => shower.rest(rests),
                    Err(RecvTimeoutError::Timeout) => {}
                    Ok(Do::End) | Err(RecvTimeoutError::Disconnected) => return,
                }
                shower.look();
            }
        });
        Self {
            tell,
            thread: Some(thread),
        }
    }

    pub fn hear(&self, told: ToldAtDevice) {
        if let Some(what) = told.what {
            let _ = self.tell.send(Do::Tell(what));
        }
    }

    pub fn rest(&self, rests: bool) {
        let _ = self.tell.send(Do::Rest(rests));
    }
}

/// Something that is to be seen, and is once that works.
struct Seen {
    card: Card,
    window: Option<Box<dyn Showing>>,
    failed: bool,
}

struct Shower {
    kit: Arc<dyn Kit>,
    out: Arc<Outgoing>,
    question: Option<Seen>,
    banner: Option<Seen>,
    /// With when it goes.
    notice: Option<(Seen, Instant)>,
    /// Tells the tray who is connected.
    meeting: Option<Meeting>,
    rests: bool,
}

fn say(out: &Outgoing, what: at_device_told::What) {
    out.now(AtDeviceTold { what: Some(what) });
}

impl Shower {
    fn hear(&mut self, what: told_at_device::What) {
        use told_at_device::What;
        match what {
            What::Question(question) => {
                self.question = Some(Seen::new(ask(question)));
            }
            What::Present(present) => {
                self.question = None;
                self.meeting = self.kit.meets().then(|| {
                    let out = self.out.clone();
                    let ended = move || say(&out, at_device_told::What::Ended(true));
                    Meeting::open(&present, ended)
                });
                self.banner = present.banner.then(|| Seen::new(bar(&present)));
            }
            What::Notice(text) => {
                let card = Card {
                    title: String::new(),
                    lines: vec![text],
                    buttons: Vec::new(),
                    left: None,
                    place: Place::Corner,
                    is_bar: false,
                };
                self.notice = Some((Seen::new(card), Instant::now() + NOTICE));
            }
        }
    }

    fn rest(&mut self, rests: bool) {
        self.rests = rests;
        for seen in self.banner.iter().chain(self.notice.iter().map(|n| &n.0)) {
            if let Some(window) = &seen.window {
                window.rest(rests);
            }
        }
    }

    /// Opens what is not there yet, and closes what had its time.
    fn look(&mut self) {
        self.notice.take_if(|(_, until)| Instant::now() >= *until);
        let out = self.out.clone();
        if let Some(seen) = &mut self.question {
            seen.open(&*self.kit, false, move |button| {
                say(&out, at_device_told::What::Allowed(button == 0));
            });
        }
        let out = self.out.clone();
        if let Some(seen) = &mut self.banner {
            seen.open(&*self.kit, self.rests, move |_| {
                say(&out, at_device_told::What::Ended(true));
            });
        }
        if let Some((seen, _)) = &mut self.notice {
            seen.open(&*self.kit, self.rests, |_| {});
        }
    }
}

impl Seen {
    fn new(card: Card) -> Self {
        Self {
            card,
            window: None,
            failed: false,
        }
    }

    fn open(&mut self, kit: &dyn Kit, rests: bool, pressed: impl FnMut(usize) + Send + 'static) {
        if self.window.is_some() {
            return;
        }
        match kit.panel(self.card.clone(), Box::new(pressed)) {
            Ok(window) => {
                window.rest(rests);
                self.window = Some(window);
            }
            // Said once: it is tried again.
            Err(error) => {
                if !std::mem::replace(&mut self.failed, true) {
                    tracing::warn!(error, "whoever is at the device cannot be shown something");
                }
            }
        }
    }
}

fn ask(question: Question) -> Card {
    let outcome = match question.allow_unanswered {
        true => "Allowed in",
        false => "Denied in",
    };
    let left = Duration::from_millis(question.milliseconds.into());
    Card {
        title: question.title,
        lines: vec![
            format!(
                "{} would like to see and control this screen.",
                question.who
            ),
            question.message,
        ],
        buttons: vec!["Allow".into(), "Deny".into()],
        left: Some((outcome.into(), Instant::now() + left)),
        place: Place::Middle,
        is_bar: false,
    }
}

fn bar(present: &Present) -> Card {
    let end = present.may_end.then(|| "End Session".to_owned());
    Card {
        title: String::new(),
        lines: vec![format!("{} is connected", present.who)],
        buttons: end.into_iter().collect(),
        left: None,
        place: Place::Top,
        is_bar: true,
    }
}
