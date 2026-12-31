// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A Mac's mouse and keyboard, as the system says they are: only where
//! `OUTPOST_TEST_INPUT` says that nobody's own are taken, as on CI's runners,
//! and where Accessibility is allowed for whoever runs this.

#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, clippy::print_stderr)]

use std::{
    io::Write,
    process::{Command, Stdio},
    sync::mpsc::{Receiver, channel},
    thread::sleep,
    time::{Duration, Instant},
};

use input::{
    Act, Button, Hands,
    clipboard::{self, Clipboard, Copied, MOST, Put},
};
use objc2_core_graphics::{CGEvent, CGEventSource, CGEventSourceStateID, CGMouseButton};

const SESSION: CGEventSourceStateID = CGEventSourceStateID::CombinedSessionState;

fn is_allowed() -> bool {
    if std::env::var_os("OUTPOST_TEST_INPUT").is_none() {
        eprintln!("skipped: OUTPOST_TEST_INPUT is not set");
        return false;
    }
    if !input::may_act() {
        eprintln!("skipped: Accessibility is not allowed");
        return false;
    }
    true
}

fn soon(what: &str, is_so: impl Fn() -> bool) {
    let until = Instant::now() + Duration::from_secs(3);
    while !is_so() {
        assert!(Instant::now() < until, "{what}");
        sleep(Duration::from_millis(10));
    }
}

#[test]
fn what_is_done_here_reaches_the_system() {
    if !is_allowed() {
        return;
    }
    let mut hands = Hands::new(input::open());
    let places = capture::places().unwrap();
    let place = &places[0];
    let (x, y) = (place.display.x + 200, place.display.y + 150);
    hands.act(Act::Move { x, y }).unwrap();
    let wanted = place.point(x, y);
    soon("the mouse is there", || {
        let at = CGEvent::location(CGEvent::new(None).as_deref());
        (at.x - wanted.0).abs() < 1.5 && (at.y - wanted.1).abs() < 1.5
    });

    let shift = |down| Act::Key {
        code: 0x2a,
        extended: false,
        down,
    };
    let is_shift_down = || CGEventSource::key_state(SESSION, 0x38);
    hands.act(shift(true)).unwrap();
    soon("Shift is down", is_shift_down);
    hands.act(shift(false)).unwrap();
    soon("Shift is up", || !is_shift_down());

    // The middle one does nothing on an empty desktop.
    let is_button_down = || CGEventSource::button_state(SESSION, CGMouseButton::Center);
    let middle = Act::Button {
        button: Button::Middle,
        down: true,
    };
    hands.act(middle).unwrap();
    hands.act(shift(true)).unwrap();
    soon("both are held", || is_button_down() && is_shift_down());
    drop(hands);
    soon("both are let go of", || {
        !is_button_down() && !is_shift_down()
    });
}

#[test]
fn blocking_is_refused_with_a_reason() {
    assert!(input::can_block().unwrap_err().0.ends_with('.'));
    assert!(Hands::new(input::open()).block(true).is_err());
}

const WITHIN: Duration = Duration::from_secs(3);

fn listens() -> (Box<dyn Clipboard>, Receiver<Copied>) {
    let (say, heard) = channel();
    let hear = move |copied| {
        let _ = say.send(copied);
    };
    (clipboard::open(Box::new(hear)).unwrap(), heard)
}

/// Longer than it takes to notice anything.
fn silent(heard: &Receiver<Copied>) -> bool {
    heard.recv_timeout(Duration::from_millis(700)).is_err()
}

/// Another program copies this text.
fn copies(text: &str) {
    let mut program = Command::new("/usr/bin/pbcopy")
        .env("LC_CTYPE", "UTF-8")
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut to = program.stdin.take().unwrap();
    to.write_all(text.as_bytes()).unwrap();
    drop(to);
    assert!(program.wait().unwrap().success());
}

fn pastes() -> String {
    let mut program = Command::new("/usr/bin/pbpaste");
    let done = program.env("LC_CTYPE", "UTF-8").output().unwrap();
    String::from_utf8(done.stdout).unwrap()
}

/// One test, as there is one clipboard.
#[test]
fn what_is_copied_goes_both_ways() {
    if !is_allowed() {
        return;
    }
    let text = |text: &str| Copied::Text(text.into());
    copies("from before");
    let (one, theirs) = listens();
    let (other, ours) = listens();
    assert!(silent(&ours) && silent(&theirs));
    assert_eq!(one.read().unwrap(), Some(text("from before")));
    // Each hears the other, and not itself; and lines end as they do here.
    one.put(Put::Text("one\r\n€😀".into()));
    assert_eq!(ours.recv_timeout(WITHIN).unwrap(), text("one\n€😀"));
    other.put(Put::Text("two".into()));
    assert_eq!(theirs.recv_timeout(WITHIN).unwrap(), text("two"));
    // The same again changes nothing: it would go around forever.
    one.put(Put::Text("two".into()));
    assert!(silent(&ours) && silent(&theirs));
    // Other programs get it, and what they copy is heard.
    assert_eq!(pastes(), "two");
    copies("drei ü");
    assert_eq!(ours.recv_timeout(WITHIN).unwrap(), text("drei ü"));
    assert_eq!(theirs.recv_timeout(WITHIN).unwrap(), text("drei ü"));
    // A picture arrives as it is, and once.
    let picture = capture::Bitmap {
        width: 300,
        height: 200,
        data: [30, 20, 10, 255].repeat(300 * 200),
    };
    let picture = picture.to_png().unwrap();
    one.put(Put::Picture(picture.clone()));
    assert_eq!(
        ours.recv_timeout(WITHIN).unwrap(),
        Copied::Picture(picture.clone())
    );
    other.put(Put::Picture(picture));
    assert!(silent(&ours) && silent(&theirs));
    // More text than is passed on.
    copies(&"a".repeat(MOST + 1));
    assert_eq!(ours.recv_timeout(WITHIN).unwrap(), Copied::TooLarge);
}
