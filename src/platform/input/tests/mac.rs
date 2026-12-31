// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A Mac's mouse and keyboard, as the system says they are: only where
//! `OUTPOST_TEST_INPUT` says that nobody's own are taken, as on CI's runners,
//! and where Accessibility is allowed for whoever runs this.

#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, clippy::print_stderr)]

use std::{
    thread::sleep,
    time::{Duration, Instant},
};

use input::{Act, Button, Hands};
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
