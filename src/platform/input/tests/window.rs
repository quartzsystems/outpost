// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Real input into a window of our own. It takes the mouse and the keyboard
//! of the machine it runs on, so it only does anything where
//! `OUTPOST_TEST_INPUT` is set: on CI's runners.

#![cfg(windows)]
#![allow(
    unsafe_code,
    clippy::unwrap_used,
    clippy::undocumented_unsafe_blocks,
    clippy::print_stderr
)]

use std::{
    cell::RefCell,
    ptr::{null, null_mut},
    time::{Duration, Instant},
};

use input::{Act, Button, Hands};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetForegroundWindow,
            MSG, PM_REMOVE, PeekMessageW, RegisterClassW, SW_SHOW, SetForegroundWindow, ShowWindow,
            WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE,
            WM_MOUSEWHEEL, WM_XBUTTONDOWN, WM_XBUTTONUP, WNDCLASSW, WS_EX_TOPMOST, WS_POPUP,
        },
    },
    w,
};

thread_local! {
    static HEARD: RefCell<Vec<(u32, WPARAM, LPARAM)>> = const { RefCell::new(Vec::new()) };
}

unsafe extern "system" fn hear(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    HEARD.with_borrow_mut(|h| h.push((message, w, l)));
    unsafe { DefWindowProcW(window, message, w, l) }
}

fn pump(until: impl Fn(&[(u32, WPARAM, LPARAM)]) -> bool) -> bool {
    let limit = Instant::now() + Duration::from_secs(5);
    while Instant::now() < limit {
        let mut message = MSG::default();
        while unsafe { PeekMessageW(&raw mut message, null_mut(), 0, 0, PM_REMOVE) } != 0 {
            unsafe { DispatchMessageW(&raw const message) };
        }
        if HEARD.with_borrow(|h| until(h)) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    false
}

#[test]
fn a_window_gets_what_is_sent() {
    if std::env::var_os("OUTPOST_TEST_INPUT").is_none() {
        eprintln!("skipped: OUTPOST_TEST_INPUT is not set");
        return;
    }
    let class = WNDCLASSW {
        lpfnWndProc: Some(hear),
        lpszClassName: w!("OutpostInputTest"),
        ..WNDCLASSW::default()
    };
    let window = unsafe {
        RegisterClassW(&raw const class);
        CreateWindowExW(
            WS_EX_TOPMOST,
            w!("OutpostInputTest"),
            w!("Outpost"),
            WS_POPUP,
            100,
            100,
            400,
            300,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        )
    };
    assert!(!window.is_null());
    unsafe {
        ShowWindow(window, SW_SHOW);
        SetForegroundWindow(window);
    }
    // The hands follow to the desktop with the input, which a thread with
    // windows cannot: they are another's, as in the helper.
    let (act, acts) = std::sync::mpsc::channel::<Act>();
    let hands = std::thread::spawn(move || {
        let mut hands = Hands::new(input::open());
        for act in acts {
            hands.act(act).unwrap();
        }
    });
    let left = |down| Act::Button {
        button: Button::Left,
        down,
    };
    let back = |down| Act::Button {
        button: Button::Back,
        down,
    };
    // A click makes ours the window that has the keyboard.
    for a in [
        Act::Move { x: 150, y: 130 },
        left(true),
        left(false),
        Act::Move { x: 163, y: 177 },
        back(true),
        back(false),
        Act::Wheel {
            vertical: -240,
            horizontal: 0,
        },
        Act::Wheel {
            vertical: 0,
            horizontal: 120,
        },
    ] {
        act.send(a).unwrap();
    }
    let has = |h: &[(u32, WPARAM, LPARAM)], what| h.iter().any(|(m, ..)| *m == what);
    let all = [
        WM_LBUTTONDOWN,
        WM_LBUTTONUP,
        WM_XBUTTONDOWN,
        WM_XBUTTONUP,
        WM_MOUSEWHEEL,
        WM_MOUSEHWHEEL,
    ];
    let heard = pump(|h| all.iter().all(|m| has(h, *m)));
    let what = HEARD.with_borrow(Clone::clone);
    assert!(heard, "{what:x?}");
    // To the pixel.
    assert!(
        what.iter()
            .any(|(m, _, l)| *m == WM_MOUSEMOVE && *l == (77 << 16 | 63)),
        "{what:x?}"
    );
    assert_eq!(unsafe { GetForegroundWindow() }, window);
    // The letter A, by its place, and the right Ctrl, which is let go of when
    // nobody is there any more.
    let key = |code, extended, down| Act::Key {
        code,
        extended,
        down,
    };
    act.send(key(0x1e, false, true)).unwrap();
    act.send(key(0x1e, false, false)).unwrap();
    act.send(key(0x1d, true, true)).unwrap();
    drop(act);
    hands.join().unwrap();
    let of = |h: &[(u32, WPARAM, LPARAM)], what, scan: isize| {
        h.iter()
            .any(|(m, _, l)| *m == what && l >> 16 & 0x1ff == scan)
    };
    let heard = pump(|h| {
        of(h, WM_KEYDOWN, 0x1e)
            && of(h, WM_KEYUP, 0x1e)
            && of(h, WM_KEYDOWN, 0x11d)
            && of(h, WM_KEYUP, 0x11d)
    });
    assert!(heard, "{:x?}", HEARD.with_borrow(Clone::clone));
    unsafe { DestroyWindow(window) };
}
