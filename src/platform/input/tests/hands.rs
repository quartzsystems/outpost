// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The mouse and the keyboard of an X server, seen from a window of another
//! program: only where `OUTPOST_TEST_INPUT` says that nobody's own are taken,
//! as on CI's runners.

#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::print_stderr)]

use std::{
    thread::sleep,
    time::{Duration, Instant},
};

use input::{Act, Button, Hands};
use x11rb::{
    COPY_DEPTH_FROM_PARENT, COPY_FROM_PARENT,
    connection::Connection,
    protocol::{
        Event,
        xinput::{ConnectionExt as _, Device, DeviceType},
        xproto::{ConnectionExt as _, CreateWindowAux, EventMask, InputFocus, WindowClass},
        xtest::ConnectionExt as _,
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

fn is_allowed() -> bool {
    let is = std::env::var_os("OUTPOST_TEST_INPUT").is_some();
    if !is {
        eprintln!("skipped: OUTPOST_TEST_INPUT is not set");
    }
    is
}

/// A window in front of everything, with the keyboard.
struct Window {
    server: RustConnection,
    id: u32,
    /// What was typed: X's names, in the order they came.
    typed: Vec<u32>,
    buttons: Vec<(u8, bool)>,
    keys: Vec<(u8, bool)>,
    at: (i16, i16),
}

impl Window {
    fn new() -> Self {
        let (server, screen) = x11rb::connect(None).unwrap();
        let root = server.setup().roots[screen].root;
        let id = server.generate_id().unwrap();
        let hears = EventMask::KEY_PRESS
            | EventMask::KEY_RELEASE
            | EventMask::BUTTON_PRESS
            | EventMask::BUTTON_RELEASE
            | EventMask::POINTER_MOTION;
        let how = CreateWindowAux::new()
            .event_mask(hears)
            .override_redirect(1);
        server
            .create_window(
                COPY_DEPTH_FROM_PARENT,
                id,
                root,
                0,
                0,
                400,
                300,
                0,
                WindowClass::INPUT_OUTPUT,
                COPY_FROM_PARENT,
                &how,
            )
            .unwrap();
        server.map_window(id).unwrap();
        server.sync().unwrap();
        let window = Self {
            server,
            id,
            typed: Vec::new(),
            buttons: Vec::new(),
            keys: Vec::new(),
            at: (0, 0),
        };
        // A window manager that has just begun takes the keyboard once more.
        let mut since = Instant::now();
        while since.elapsed() < Duration::from_millis(700) {
            if window.focus() != id {
                let now = x11rb::CURRENT_TIME;
                let focus = InputFocus::PARENT;
                window.server.set_input_focus(focus, id, now).unwrap();
                since = Instant::now();
            }
            sleep(Duration::from_millis(20));
        }
        window
    }

    fn focus(&self) -> u32 {
        let focus = self.server.get_input_focus().unwrap();
        focus.reply().unwrap().focus
    }

    fn hears(&mut self, event: &Event) {
        match event {
            Event::KeyPress(key) => {
                self.keys.push((key.detail, true));
                // As programs do: what the key is now, not what it was.
                let mapping = self.server.get_keyboard_mapping(key.detail, 1).unwrap();
                let symbols = mapping.reply().unwrap().keysyms;
                let shift = usize::from(u16::from(key.state) & 1);
                self.typed.push(symbols[shift]);
            }
            Event::KeyRelease(key) => self.keys.push((key.detail, false)),
            Event::ButtonPress(b) => self.buttons.push((b.detail, true)),
            Event::ButtonRelease(b) => self.buttons.push((b.detail, false)),
            Event::MotionNotify(at) => self.at = (at.event_x, at.event_y),
            _ => {}
        }
    }

    fn waits(&mut self, what: impl Fn(&Self) -> bool) -> bool {
        let until = Instant::now() + Duration::from_secs(2);
        while !what(self) {
            if Instant::now() > until {
                return false;
            }
            match self.server.poll_for_event().unwrap() {
                Some(event) => self.hears(&event),
                None => sleep(Duration::from_millis(2)),
            }
        }
        true
    }
}

fn key(code: u16, extended: bool, down: bool) -> Act {
    Act::Key {
        code,
        extended,
        down,
    }
}

/// What X calls these characters.
fn names(text: &str) -> Vec<u32> {
    let name = |c: char| match c {
        '\n' => 0xff0d,
        c if u32::from(c) < 0x100 => c.into(),
        c => 0x0100_0000 | u32::from(c),
    };
    text.chars().map(name).collect()
}

#[test]
fn what_is_done_here_reaches_the_window_in_front() {
    if !is_allowed() {
        return;
    }
    let mut window = Window::new();
    let mut hands = Hands::new(input::open());
    hands.act(Act::Move { x: 40, y: 50 }).unwrap();
    assert!(window.waits(|w| w.at == (40, 50)), "{:?}", window.at);
    for (button, number) in [
        (Button::Left, 1),
        (Button::Middle, 2),
        (Button::Right, 3),
        (Button::Back, 8),
        (Button::Forward, 9),
    ] {
        window.buttons.clear();
        for down in [true, false] {
            hands.act(Act::Button { button, down }).unwrap();
        }
        let pressed = [(number, true), (number, false)];
        assert!(window.waits(|w| w.buttons == pressed), "{button:?}");
    }
    window.buttons.clear();
    let wheel = Act::Wheel {
        vertical: -240,
        horizontal: 120,
    };
    hands.act(wheel).unwrap();
    let turned = [5, 5, 7].map(|b| [(b, true), (b, false)]).concat();
    assert!(
        window.waits(|w| w.buttons == turned),
        "{:?}",
        window.buttons
    );

    // A, the right Ctrl and the arrow up, by their places.
    for (code, extended, number) in [(0x1e, false, 38), (0x1d, true, 105), (0x48, true, 111)] {
        window.keys.clear();
        hands.act(key(code, extended, true)).unwrap();
        hands.act(key(code, extended, false)).unwrap();
        let pressed = [(number, true), (number, false)];
        assert!(
            window.waits(|w| w.keys == pressed),
            "{:?}, focus {:x}, window {:x}",
            window.keys,
            window.focus(),
            window.id
        );
    }

    // Whatever the layout has, and more of them than there are keys to lend.
    let text = "Aa1!~\nüß€😀Жшщ漢字한あいうえおかき";
    window.typed.clear();
    for c in text.chars() {
        hands.act(Act::Type(c)).unwrap();
        // It looks them up as they come, as programs do.
        while let Some(event) = window.server.poll_for_event().unwrap() {
            window.hears(&event);
        }
    }
    const SHIFT: u32 = 0xffe1;
    let typed = |w: &Window| {
        let typed = w.typed.iter().copied();
        typed.filter(|s| *s != SHIFT).collect::<Vec<_>>()
    };
    let named = names(text);
    assert!(window.waits(|w| typed(w).len() >= named.len()), "{text}");
    assert_eq!(typed(&window), named);

    // What is held is let go of, and no key stays lent.
    let mapping = |w: &Window| {
        let first = w.server.setup().min_keycode;
        let all = w
            .server
            .get_keyboard_mapping(first, 255 - first + 1)
            .unwrap();
        all.reply().unwrap().keysyms
    };
    assert!(mapping(&window).contains(&names("き")[0]));
    window.keys.clear();
    hands.act(key(0x2a, false, true)).unwrap();
    drop(hands);
    assert!(window.waits(|w| w.keys == [(50, true), (50, false)]));
    assert!(
        !mapping(&window)
            .iter()
            .any(|s| names(text)[7..].contains(s))
    );
}

#[test]
fn the_devices_own_do_nothing_while_they_are_blocked() {
    if !is_allowed() {
        return;
    }
    let mut window = Window::new();
    let server = &window.server;
    server
        .xinput_xi_query_version(2, 2)
        .unwrap()
        .reply()
        .unwrap();
    let all = server.xinput_xi_query_device(Device::ALL).unwrap();
    let all = all.reply().unwrap().infos;
    let own = |kind| {
        let mut own = all.iter().filter(|d| d.type_ == kind);
        own.find(|d| !String::from_utf8_lossy(&d.name).contains("XTEST"))
    };
    let Some(keyboard) = own(DeviceType::SLAVE_KEYBOARD).map(|d| d.deviceid) else {
        eprintln!("skipped: there is no keyboard");
        return;
    };
    let extension = server.query_extension(b"XInputExtension").unwrap();
    let first = extension.reply().unwrap().first_event;
    // As if by hand: with the events of that very device.
    let by_hand = |window: &Window, down| {
        let what = first + if down { 1 } else { 2 };
        let id = u8::try_from(keyboard).unwrap();
        let sent = window.server.xtest_fake_input(what, 38, 0, 0, 0, 0, id);
        sent.unwrap().check().unwrap();
    };
    let presses = |window: &mut Window| {
        window.keys.clear();
        by_hand(window, true);
        by_hand(window, false);
        window.waits(|w| w.keys == [(38, true), (38, false)])
    };
    let mut hands = Hands::new(input::open());
    assert!(presses(&mut window), "it works");
    hands.block(true).unwrap();
    assert!(!presses(&mut window), "it is blocked");
    window.keys.clear();
    hands.act(key(0x1e, false, true)).unwrap();
    hands.act(key(0x1e, false, false)).unwrap();
    assert!(window.waits(|w| w.keys == [(38, true), (38, false)]));
    assert!(!hands.was_unblocked());
    hands.block(false).unwrap();
    assert!(presses(&mut window), "it works again");
}
