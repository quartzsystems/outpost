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
            TranslateMessage, WM_CHAR, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP,
            WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_XBUTTONDOWN, WM_XBUTTONUP, WNDCLASSW,
            WS_EX_TOPMOST, WS_POPUP,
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
            unsafe {
                TranslateMessage(&raw const message);
                DispatchMessageW(&raw const message);
            };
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
        // Whoever blocks the device's own input goes on acting.
        hands.block(true).unwrap();
        assert!(!hands.was_unblocked());
        for act in acts {
            hands.act(act).unwrap();
        }
        assert!(!hands.was_unblocked());
        drop(hands);
        let mut others = input::open();
        assert!(!others.is_blocked(), "it is undone");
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
    // A text: what the layout has by its keys, the rest by value.
    HEARD.with_borrow_mut(Vec::clear);
    let text = "Ab1!é€\t\n";
    std::thread::spawn(move || {
        let mut hands = Hands::new(input::open());
        for c in text.chars() {
            hands.act(Act::Type(c)).unwrap();
        }
    })
    .join()
    .unwrap();
    let typed = |h: &[(u32, WPARAM, LPARAM)]| -> String {
        let letters = h.iter().filter(|(m, ..)| *m == WM_CHAR);
        let units: Vec<u16> = letters.map(|(_, w, _)| *w as u16).collect();
        String::from_utf16_lossy(&units).replace('\r', "\n")
    };
    let heard = pump(|h| typed(h).chars().count() == text.chars().count());
    let what = HEARD.with_borrow(Clone::clone);
    assert!(heard && typed(&what) == text, "{:?}", typed(&what));
    unsafe { DestroyWindow(window) };
}

/// Takes the clipboard, so it is for CI's runners as well.
#[test]
fn what_is_copied_is_heard_but_not_from_before_nor_what_is_secret() {
    use input::clipboard::{Copied, open, text};
    if std::env::var_os("OUTPOST_TEST_INPUT").is_none() {
        eprintln!("skipped: OUTPOST_TEST_INPUT is not set");
        return;
    }
    let within = Duration::from_secs(5);
    let (say, theirs) = std::sync::mpsc::channel();
    let one = open(Box::new(move |c| say.send(c).unwrap())).unwrap();
    one.put("from before".into());
    let until = Instant::now() + within;
    while text().unwrap() != Some(Copied::Text("from before".into())) {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(10));
    }
    let (say, ours) = std::sync::mpsc::channel();
    let other = open(Box::new(move |c| say.send(c).unwrap())).unwrap();
    assert!(ours.recv_timeout(Duration::from_millis(300)).is_err());
    // Each hears the other, and not itself.
    one.put("one\r\n€😀".into());
    let heard = ours.recv_timeout(within).unwrap();
    assert_eq!(heard, Copied::Text("one\r\n€😀".into()));
    other.put("two".into());
    let heard = theirs.recv_timeout(within).unwrap();
    assert_eq!(heard, Copied::Text("two".into()));
    // The same again changes nothing: it would go around forever.
    one.put("two".into());
    assert!(ours.recv_timeout(Duration::from_millis(300)).is_err());
    // As password managers do it.
    let marked = "Add-Type -AssemblyName System.Windows.Forms;\
        $d = New-Object System.Windows.Forms.DataObject;\
        $d.SetText('a password');\
        $d.SetData('ExcludeClipboardContentFromMonitorProcessing', 'x');\
        [System.Windows.Forms.Clipboard]::SetDataObject($d, $true)";
    let done = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-Sta", "-Command", marked])
        .status();
    assert!(done.unwrap().success());
    assert_eq!(text().unwrap(), Some(Copied::Text("a password".into())));
    let heard = ours.recv_timeout(Duration::from_millis(500));
    assert!(heard.is_err(), "{heard:?}");
}
