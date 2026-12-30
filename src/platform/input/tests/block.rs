// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Whether a block holds. A runner has no mouse of its own that somebody
//! could move, but Windows blocks what any other thread sends as well, so
//! another thread is the person at the device. What a real touchpad does can
//! only be seen on a laptop. Only where `OUTPOST_TEST_INPUT` is set: on CI's
//! runners.

#![cfg(windows)]
#![allow(
    unsafe_code,
    clippy::unwrap_used,
    clippy::undocumented_unsafe_blocks,
    clippy::print_stderr
)]

use std::{
    ptr::{null, null_mut},
    thread,
    time::{Duration, Instant},
};

use input::{Act, Hands};
use windows_sys::{
    Win32::{
        Foundation::POINT,
        System::StationsAndDesktops::{
            CloseDesktop, CreateDesktopW, OpenInputDesktop, SwitchDesktop,
        },
        UI::{
            Input::{
                KeyboardAndMouse::BlockInput,
                Pointer::{
                    InitializeTouchInjection, InjectTouchInput, POINTER_FLAG_DOWN,
                    POINTER_FLAG_INCONTACT, POINTER_FLAG_INRANGE, POINTER_FLAG_UP,
                    POINTER_TOUCH_INFO, TOUCH_FEEDBACK_NONE,
                },
            },
            WindowsAndMessaging::{GetCursorPos, PT_TOUCH},
        },
    },
    w,
};

const GENERIC_ALL: u32 = 0x1000_0000;

fn is_for_a_runner() -> bool {
    let is = std::env::var_os("OUTPOST_TEST_INPUT").is_some();
    if !is {
        eprintln!("skipped: OUTPOST_TEST_INPUT is not set");
    }
    is
}

/// Fails where this thread's desktop is not the one that is shown.
fn cursor() -> (i32, i32) {
    service::desktop::follow().unwrap();
    let mut at = POINT::default();
    let done = unsafe { GetCursorPos(&raw mut at) };
    assert_ne!(done, 0, "{}", std::io::Error::last_os_error());
    (at.x, at.y)
}

/// Somebody at the device moves the mouse; whether the pointer moved.
fn moves() -> bool {
    thread::spawn(|| {
        let (x, y) = cursor();
        let _ = input::by_hand().act(Act::Move { x: x + 9, y: y + 9 });
        thread::sleep(Duration::from_millis(30));
        cursor() != (x, y)
    })
    .join()
    .unwrap()
}

/// Whether the block is said to be over before this time has passed.
fn ends_within(hands: &mut Hands, limit: Duration) -> bool {
    let until = Instant::now() + limit;
    while Instant::now() < until {
        if hands.was_unblocked() {
            return true;
        }
        thread::sleep(Duration::from_millis(20));
    }
    false
}

#[test]
fn a_block_stays_while_it_is_looked_after() {
    if !is_for_a_runner() {
        return;
    }
    let mut hands = Hands::new(input::open());
    hands.act(Act::Move { x: 300, y: 300 }).unwrap();
    assert!(moves(), "nothing is blocked yet");
    hands.block(true).unwrap();
    // On twice is on.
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

#[test]
fn it_is_noticed_when_windows_lifts_it() {
    if !is_for_a_runner() {
        return;
    }
    let mut hands = Hands::new(input::open());
    hands.block(true).unwrap();
    assert!(!ends_within(&mut hands, Duration::from_millis(500)));
    // As Ctrl+Alt+Del does, which nobody can press here.
    assert_ne!(unsafe { BlockInput(0) }, 0, "it was on");
    assert!(ends_within(&mut hands, Duration::from_secs(1)));
    assert!(
        !hands.is_blocking() && moves(),
        "whoever is there has it again"
    );
    // And it can be had once more.
    hands.block(true).unwrap();
    assert!(!moves());
    hands.block(false).unwrap();
    assert!(moves());
}

/// What Windows does with fingers. Nothing is asserted of it: whether there can
/// be any without a touch screen is up to the system.
#[test]
fn what_becomes_of_a_touch_is_said() {
    if !is_for_a_runner() {
        return;
    }
    let mut hands = Hands::new(input::open());
    for blocked in [false, true] {
        hands.block(blocked).unwrap();
        hands.act(Act::Move { x: 300, y: 300 }).unwrap();
        let done = thread::spawn(touches).join().unwrap();
        thread::sleep(Duration::from_millis(100));
        let at = cursor();
        eprintln!("touched with a block: {blocked}: {done:?}, the pointer is at {at:?}");
    }
}

fn touches() -> std::io::Result<()> {
    let mut finger = POINTER_TOUCH_INFO::default();
    finger.pointerInfo.pointerType = PT_TOUCH;
    finger.pointerInfo.ptPixelLocation = POINT { x: 420, y: 420 };
    let good = |done| match done {
        0 => Err(std::io::Error::last_os_error()),
        _ => Ok(()),
    };
    unsafe {
        good(InitializeTouchInjection(1, TOUCH_FEEDBACK_NONE))?;
        for flags in [
            POINTER_FLAG_DOWN | POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT,
            POINTER_FLAG_UP,
        ] {
            finger.pointerInfo.pointerFlags = flags;
            good(InjectTouchInput(1, &raw const finger))?;
            thread::sleep(Duration::from_millis(30));
        }
    }
    Ok(())
}

/// Requests for permission are asked on a desktop of their own.
#[test]
fn it_holds_when_another_desktop_has_the_input() {
    if !is_for_a_runner() {
        return;
    }
    let mut hands = Hands::new(input::open());
    hands.block(true).unwrap();
    let (before, other) = unsafe {
        let before = OpenInputDesktop(0, 0, GENERIC_ALL);
        let name = w!("OutpostBlockTest");
        (
            before,
            CreateDesktopW(name, null(), null(), 0, GENERIC_ALL, null_mut()),
        )
    };
    assert!(!before.is_null() && !other.is_null());
    for desktop in [other, before] {
        assert_ne!(unsafe { SwitchDesktop(desktop) }, 0);
        let ended = ends_within(&mut hands, Duration::from_secs(1));
        let moved = moves();
        eprintln!("after another desktop has the input: ended {ended}, others move: {moved}");
        // Wherever it is, what is said is so.
        assert_eq!(ended, moved);
    }
    unsafe {
        CloseDesktop(other);
        CloseDesktop(before);
    }
    drop(hands);
    assert!(moves());
}
