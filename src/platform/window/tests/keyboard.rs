// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The hook beside raw input, with keys as a keyboard would send them. It
//! takes the keyboard of the machine it runs on, so it only does anything
//! where `OUTPOST_TEST_INPUT` is set: on CI's runners.

#![cfg(windows)]
#![allow(
    unsafe_code,
    clippy::unwrap_used,
    clippy::undocumented_unsafe_blocks,
    clippy::print_stderr
)]

use std::{
    ptr::{null, null_mut},
    sync::mpsc::{Receiver, channel},
    time::{Duration, Instant},
};

use raw_window_handle::{DisplayHandle, HandleError, HasDisplayHandle};
use window::{Keyboard, Pressed};
use windows_sys::{
    Win32::{
        Foundation::HWND,
        UI::{
            Input::{
                KeyboardAndMouse::{
                    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_KEYUP,
                    KEYEVENTF_SCANCODE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEINPUT,
                    SendInput,
                },
                RAWINPUTDEVICE, RIDEV_REMOVE, RegisterRawInputDevices,
            },
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
                GetForegroundWindow, MSG, PM_REMOVE, PeekMessageW, RegisterClassW, SW_SHOW,
                SetCursorPos, SetForegroundWindow, ShowWindow, WNDCLASSW, WS_EX_TOPMOST, WS_POPUP,
            },
        },
    },
    w,
};

/// Windows has one place for windows.
struct Here;

impl HasDisplayHandle for Here {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        Ok(DisplayHandle::windows())
    }
}

fn pump(lasts: Duration) {
    let until = Instant::now() + lasts;
    while Instant::now() < until {
        let mut message = MSG::default();
        while unsafe { PeekMessageW(&raw mut message, null_mut(), 0, 0, PM_REMOVE) } != 0 {
            unsafe { DispatchMessageW(&raw const message) };
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn send(input: INPUT) {
    let size = i32::try_from(size_of::<INPUT>()).unwrap();
    assert_eq!(unsafe { SendInput(1, &raw const input, size) }, 1);
}

fn key(down: bool, mark: usize) {
    let up = if down { 0 } else { KEYEVENTF_KEYUP };
    let ki = KEYBDINPUT {
        wVk: 0,
        wScan: 0x1e,
        dwFlags: KEYEVENTF_SCANCODE | up,
        time: 0,
        dwExtraInfo: mark,
    };
    send(INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki },
    });
}

fn click() {
    unsafe { SetCursorPos(150, 130) };
    for flags in [MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP] {
        let mi = MOUSEINPUT {
            dwFlags: flags,
            ..MOUSEINPUT::default()
        };
        send(INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 { mi },
        });
    }
}

/// Raw input from the keyboard, as a window toolkit asks for it by itself.
fn raw(window: Option<HWND>) {
    let device = RAWINPUTDEVICE {
        usUsagePage: 1,
        usUsage: 6,
        dwFlags: if window.is_some() { 0 } else { RIDEV_REMOVE },
        hwndTarget: window.unwrap_or_default(),
    };
    let size = u32::try_from(size_of::<RAWINPUTDEVICE>()).unwrap();
    assert_ne!(
        unsafe { RegisterRawInputDevices(&raw const device, 1, size) },
        0
    );
}

/// Other programs on a runner come and go, and may take the keyboard with them.
fn come_to_front(window: HWND) {
    for _ in 0..5 {
        if unsafe { GetForegroundWindow() } == window {
            return;
        }
        eprintln!("in front instead: {:?}", window::in_front());
        unsafe { SetForegroundWindow(window) };
        click();
        pump(Duration::from_millis(500));
    }
}

/// How much of a key that is pressed and let go of the hook has.
fn heard(window: HWND, keys: &Receiver<Pressed>, mark: usize) -> usize {
    come_to_front(window);
    key(true, mark);
    key(false, mark);
    pump(Duration::from_millis(500));
    keys.try_iter().count()
}

#[test]
fn the_hook_has_no_keys_while_its_own_program_asks_for_raw_input() {
    if std::env::var_os("OUTPOST_TEST_INPUT").is_none() {
        eprintln!("skipped: OUTPOST_TEST_INPUT is not set");
        return;
    }
    let class = WNDCLASSW {
        lpfnWndProc: Some(DefWindowProcW),
        lpszClassName: w!("OutpostKeyboardTest"),
        ..WNDCLASSW::default()
    };
    let window = unsafe {
        RegisterClassW(&raw const class);
        CreateWindowExW(
            WS_EX_TOPMOST,
            w!("OutpostKeyboardTest"),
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
    click();
    pump(Duration::from_millis(500));
    let front = window::in_front();
    assert_eq!(unsafe { GetForegroundWindow() }, window, "{front:?}");

    let (say, keys) = channel();
    let keyboard = Keyboard::new(Box::new(Here), window as isize, move |p| {
        say.send(p).unwrap()
    })
    .unwrap();
    assert_eq!(heard(window, &keys, 0), 0, "nothing is taken yet");
    keyboard.take(true);
    let without = heard(window, &keys, 0);
    raw(Some(window));
    let beside = heard(window, &keys, 0);
    raw(None);
    let after = heard(window, &keys, 0);
    let front = window::in_front();
    eprintln!("without raw input {without}, beside it {beside}, after it {after}, {front:?}");
    // The second is Windows' doing, and why the viewer must ask for none.
    assert_eq!((without, beside, after), (2, 0, 2));
    // What a session on this very computer types does not go around in circles.
    assert_eq!(heard(window, &keys, input::MARK), 0);
    assert!(!keyboard.is_deaf());
    drop(keyboard);
    unsafe { DestroyWindow(window) };
}
