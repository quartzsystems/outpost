// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Whether a block holds. A runner has no mouse of its own that somebody
//! could move, but Windows blocks what any other thread sends as well, so
//! another thread is the person at the device. Only where
//! `OUTPOST_TEST_INPUT` is set: on CI's runners.

#![cfg(windows)]
#![allow(
    unsafe_code,
    clippy::unwrap_used,
    clippy::undocumented_unsafe_blocks,
    clippy::print_stderr
)]

use std::{
    io, thread,
    time::{Duration, Instant},
};

use input::{Act, Hands};
use windows_sys::Win32::{
    Foundation::POINT,
    UI::{
        Input::KeyboardAndMouse::{
            BlockInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MOVE, MOUSEINPUT, SendInput,
        },
        WindowsAndMessaging::GetCursorPos,
    },
};

fn cursor() -> (i32, i32) {
    let mut at = POINT::default();
    assert_ne!(unsafe { GetCursorPos(&raw mut at) }, 0);
    (at.x, at.y)
}

/// Somebody at the device moves the mouse; whether the pointer moved.
fn moves() -> bool {
    thread::spawn(|| {
        let before = cursor();
        for by in [40, -25] {
            let mi = MOUSEINPUT {
                dx: by,
                dy: by,
                dwFlags: MOUSEEVENTF_MOVE,
                ..MOUSEINPUT::default()
            };
            let input = INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 { mi },
            };
            let size = i32::try_from(size_of::<INPUT>()).unwrap();
            unsafe { SendInput(1, &raw const input, size) };
        }
        thread::sleep(Duration::from_millis(30));
        cursor() != before
    })
    .join()
    .unwrap()
}

#[test]
fn a_block_stays_while_it_is_looked_after() {
    if std::env::var_os("OUTPOST_TEST_INPUT").is_none() {
        eprintln!("skipped: OUTPOST_TEST_INPUT is not set");
        return;
    }
    // What Windows itself says to being asked twice.
    thread::spawn(|| {
        for on in [1, 1, 1, 0, 0] {
            let done = unsafe { BlockInput(on) };
            let error = io::Error::last_os_error();
            eprintln!(
                "BlockInput({on}): {done} ({error}); others move: {}",
                moves()
            );
        }
    })
    .join()
    .unwrap();

    let mut hands = Hands::new(input::open());
    hands.act(Act::Move { x: 300, y: 300 }).unwrap();
    assert!(moves(), "nothing is blocked yet");
    hands.block(true).unwrap();
    let until = Instant::now() + Duration::from_secs(6);
    let (mut looks, mut lifted, mut moved) = (0, 0, 0);
    while Instant::now() < until {
        looks += 1;
        lifted += usize::from(hands.was_unblocked());
        moved += usize::from(moves());
        // The technician goes on.
        let x = 300 + looks;
        hands.act(Act::Move { x, y: 300 }).unwrap();
        assert_eq!(cursor(), (x, 300));
        thread::sleep(Duration::from_millis(100));
    }
    eprintln!("{looks} looks: said to be lifted {lifted} times, others moved it {moved} times");
    assert_eq!((lifted, moved), (0, 0));
    drop(hands);
    assert!(moves(), "it is given back");
}
