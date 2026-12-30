// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! `SendInput`, on the desktop that has the input.

#![allow(unsafe_code)]

mod guard;

use std::{io, ptr::null_mut};

use windows_sys::Win32::UI::{
    Input::KeyboardAndMouse::{
        BlockInput, GetKeyState, GetKeyboardLayout, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE,
        KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, KEYEVENTF_UNICODE,
        MAPVK_VK_TO_CHAR, MAPVK_VK_TO_VSC, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL,
        MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP,
        MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK,
        MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT, MapVirtualKeyExW,
        SendInput, VK_CAPITAL, VK_PAUSE, VkKeyScanExW,
    },
    WindowsAndMessaging::{
        GetForegroundWindow, GetSystemMetrics, GetWindowThreadProcessId, SM_CXVIRTUALSCREEN,
        SM_CYVIRTUALSCREEN, SM_SWAPBUTTON, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, XBUTTON1,
        XBUTTON2,
    },
};

use crate::{Act, Button, Error, Input};
use guard::Guard;

/// Num Lock's place in the PC's scan code set 1.
const NUM_LOCK: u16 = 0x45;

pub struct Session {
    /// What its input carries with it: [`crate::MARK`], or nothing.
    mark: usize,
    /// Goes with the block.
    guard: Option<Guard>,
}

impl Session {
    pub fn with(mark: usize) -> Self {
        Self { mark, guard: None }
    }
}

/// All displays together: where they begin and how large they are.
#[derive(Debug, Clone, Copy)]
struct Desktop {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

fn metric(which: i32) -> i32 {
    // SAFETY: takes a number and returns one.
    unsafe { GetSystemMetrics(which) }
}

/// Where a pixel is between the edges of all displays, which are 0 and 65536:
/// Windows rounds down, so this rounds up.
fn between(pixel: i32, start: i32, size: i32) -> i32 {
    let size = i64::from(size.max(1));
    let at = (i64::from(pixel) - i64::from(start)).clamp(0, size - 1);
    i32::try_from((at * 65536 + size - 1) / size).unwrap_or(0)
}

fn mouse(dx: i32, dy: i32, data: i32, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data.cast_unsigned(),
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// What Windows is told. It goes by where buttons are on a mouse, and we by
/// what they do: where people have `swapped` them, the left one is on the
/// right.
fn inputs(act: Act, desktop: Desktop, swapped: bool) -> Vec<INPUT> {
    match act {
        Act::Move { x, y } => vec![mouse(
            between(x, desktop.x, desktop.width),
            between(y, desktop.y, desktop.height),
            0,
            MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
        )],
        Act::Button { button, down } => {
            let button = match button {
                Button::Left if swapped => Button::Right,
                Button::Right if swapped => Button::Left,
                button => button,
            };
            let (pressed, released, data) = match button {
                Button::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
                Button::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
                Button::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
                Button::Back => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, i32::from(XBUTTON1)),
                Button::Forward => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, i32::from(XBUTTON2)),
            };
            vec![mouse(0, 0, data, if down { pressed } else { released })]
        }
        Act::Stir => vec![mouse(0, 0, 0, MOUSEEVENTF_MOVE)],
        Act::Type(c) => typed(c),
        Act::Wheel {
            vertical,
            horizontal,
        } => [
            (vertical, MOUSEEVENTF_WHEEL),
            (horizontal, MOUSEEVENTF_HWHEEL),
        ]
        .into_iter()
        .filter(|(by, _)| *by != 0)
        .map(|(by, flags)| mouse(0, 0, by, flags))
        .collect(),
        Act::Key {
            code,
            extended,
            down,
        } => {
            // Pause has a code of its own only by name: see `KeyChanged`.
            let pause = extended && code == NUM_LOCK;
            let mut flags = if pause { 0 } else { KEYEVENTF_SCANCODE };
            if extended && !pause {
                flags |= KEYEVENTF_EXTENDEDKEY;
            }
            vec![key(if pause { VK_PAUSE } else { 0 }, code, flags, down)]
        }
    }
}

fn key(name: u16, code: u16, flags: u32, down: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: name,
                wScan: code,
                dwFlags: if down { flags } else { flags | KEYEVENTF_KEYUP },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// Where keys are, in the PC's scan code set 1.
const TAB: u16 = 0x0f;
const ENTER: u16 = 0x1c;
const CTRL: u16 = 0x1d;
const SHIFT: u16 = 0x2a;
const ALT: u16 = 0x38;

/// The key that has a character, and whether it needs Shift or AltGr with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Key {
    code: u16,
    shift: bool,
    alt_gr: bool,
}

/// Which key has it in the layout of whoever has the keyboard now. `None` if
/// none does alone.
fn key_of(c: char) -> Option<Key> {
    let plain = |code| Key {
        code,
        shift: false,
        alt_gr: false,
    };
    match c {
        '\n' => return Some(plain(ENTER)),
        '\t' => return Some(plain(TAB)),
        _ => {}
    }
    let mut units = [0u16; 2];
    let [unit] = *c.encode_utf16(&mut units) else {
        return None;
    };
    // SAFETY: plain calls with numbers; without a window in front the layout
    // is this thread's.
    let (found, name, code, locked) = unsafe {
        let thread = GetWindowThreadProcessId(GetForegroundWindow(), null_mut());
        let layout = GetKeyboardLayout(thread);
        let found = VkKeyScanExW(unit, layout);
        let name = u32::from(found.cast_unsigned() & 0xff);
        // One that waits for the next letter is not typed alone.
        let waits = MapVirtualKeyExW(name, MAPVK_VK_TO_CHAR, layout) & 0x8000_0000 != 0;
        let code = MapVirtualKeyExW(name, MAPVK_VK_TO_VSC, layout);
        let locked = GetKeyState(i32::from(VK_CAPITAL)) & 1 != 0;
        (found, name, if waits { 0 } else { code }, locked)
    };
    // Caps Lock would change it.
    if found == -1 || name == 0 || (locked && c.is_alphabetic()) {
        return None;
    }
    let code = u16::try_from(code).ok().filter(|code| *code != 0)?;
    let (shift, alt_gr) = match found.cast_unsigned() >> 8 {
        0 => (false, false),
        1 => (true, false),
        6 => (false, true),
        7 => (true, true),
        _ => return None,
    };
    Some(Key {
        code,
        shift,
        alt_gr,
    })
}

/// Pressing and letting go of all that makes this character.
fn typed(c: char) -> Vec<INPUT> {
    if c.is_control() && !matches!(c, '\n' | '\t') {
        return Vec::new();
    }
    let Some(found) = key_of(c) else {
        let mut units = [0u16; 2];
        let units = c.encode_utf16(&mut units).iter();
        return units
            .flat_map(|u| [true, false].map(|down| key(0, *u, KEYEVENTF_UNICODE, down)))
            .collect();
    };
    let held = [
        (found.shift, SHIFT),
        (found.alt_gr, CTRL),
        (found.alt_gr, ALT),
        (true, found.code),
    ];
    let held = held.iter().filter(|(wanted, _)| *wanted);
    let press = |down| move |(_, code): &(bool, u16)| key(0, *code, KEYEVENTF_SCANCODE, down);
    let down = held.clone().map(press(true));
    down.chain(held.rev().map(press(false))).collect()
}

impl Input for Session {
    fn act(&mut self, act: Act) -> Result<(), Error> {
        service::desktop::follow()
            .map_err(|e| Error(format!("the desktop that has the input: {e}")))?;
        let desktop = Desktop {
            x: metric(SM_XVIRTUALSCREEN),
            y: metric(SM_YVIRTUALSCREEN),
            width: metric(SM_CXVIRTUALSCREEN),
            height: metric(SM_CYVIRTUALSCREEN),
        };
        let mut inputs = inputs(act, desktop, metric(SM_SWAPBUTTON) != 0);
        for input in &mut inputs {
            // Both have it, in places of their own.
            if input.r#type == INPUT_MOUSE {
                input.Anonymous.mi.dwExtraInfo = self.mark;
            } else {
                input.Anonymous.ki.dwExtraInfo = self.mark;
            }
        }
        if inputs.is_empty() {
            return Ok(());
        }
        let count = u32::try_from(inputs.len()).unwrap_or(0);
        let size = i32::try_from(size_of::<INPUT>()).unwrap_or(0);
        // SAFETY: that many live structures of that size.
        let sent = unsafe { SendInput(count, inputs.as_ptr(), size) };
        if sent == count {
            Ok(())
        } else {
            Err(Error(format!(
                "Windows did not take it: {}",
                io::Error::last_os_error()
            )))
        }
    }

    fn block(&mut self, on: bool) -> Result<(), Error> {
        if on == self.guard.is_some() {
            return Ok(());
        }
        if !on {
            self.guard = None;
            // SAFETY: takes a yes or no. If it is off already, that is as good.
            unsafe { BlockInput(0) };
            return Ok(());
        }
        service::desktop::follow()
            .map_err(|e| Error(format!("the desktop that has the input: {e}")))?;
        let guard = Guard::new()?;
        // SAFETY: as above.
        if unsafe { BlockInput(1) } == 0 {
            let e = io::Error::last_os_error();
            return Err(Error(format!("Windows does not block it: {e}")));
        }
        guard.arm();
        self.guard = Some(guard);
        Ok(())
    }

    fn is_blocked(&mut self) -> bool {
        if self.guard.as_ref().is_some_and(Guard::is_lifted) {
            self.guard = None;
        }
        self.guard.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // None of these send anything: this may be somebody's computer.

    #[test]
    fn every_pixel_is_hit() {
        for (start, size) in [
            (0, 1920),
            (-1920, 5760),
            (-1080, 2520),
            (0, 7680),
            (0, 1366),
        ] {
            for pixel in start..start + size {
                let at = between(pixel, start, size);
                assert_eq!(
                    ((i64::from(at) * i64::from(size)) >> 16) as i32 + start,
                    pixel
                );
            }
            assert_eq!(between(start - 50, start, size), 0);
            assert!(between(start + size + 50, start, size) < 65536);
        }
    }

    const DESKTOP: Desktop = Desktop {
        x: 0,
        y: 0,
        width: 100,
        height: 100,
    };

    #[test]
    fn keys_go_by_their_place() {
        let sent = inputs(
            Act::Key {
                code: 0x1d,
                extended: true,
                down: false,
            },
            DESKTOP,
            false,
        );
        // SAFETY: that is what the type says it holds.
        let key = unsafe { sent[0].Anonymous.ki };
        assert_eq!(
            (sent[0].r#type, key.wVk, key.wScan),
            (INPUT_KEYBOARD, 0, 0x1d)
        );
        assert_eq!(
            key.dwFlags,
            KEYEVENTF_SCANCODE | KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP
        );
    }

    #[test]
    fn pause_and_num_lock_are_two_keys() {
        let key = |extended| {
            let act = Act::Key {
                code: NUM_LOCK,
                extended,
                down: true,
            };
            // SAFETY: a key was asked for, so that is what it holds.
            let key = unsafe { inputs(act, DESKTOP, false)[0].Anonymous.ki };
            (key.wVk, key.dwFlags)
        };
        assert_eq!(key(false), (0, KEYEVENTF_SCANCODE));
        assert_eq!(key(true), (VK_PAUSE, 0));
    }

    #[test]
    fn buttons_mean_what_they_do_and_wheels_turn_both_ways() {
        let flags = |act, swapped| {
            let sent = inputs(act, DESKTOP, swapped);
            // SAFETY: only the mouse is asked for here.
            let all = sent.iter().map(|i| unsafe { i.Anonymous.mi });
            all.map(|m| (m.dwFlags, m.mouseData.cast_signed()))
                .collect::<Vec<_>>()
        };
        let left = Act::Button {
            button: Button::Left,
            down: true,
        };
        assert_eq!(flags(left, false), [(MOUSEEVENTF_LEFTDOWN, 0)]);
        assert_eq!(flags(left, true), [(MOUSEEVENTF_RIGHTDOWN, 0)]);
        let wheel = |vertical, horizontal| Act::Wheel {
            vertical,
            horizontal,
        };
        assert_eq!(flags(wheel(-120, 0), false), [(MOUSEEVENTF_WHEEL, -120)]);
        assert_eq!(
            flags(wheel(30, 60), false),
            [(MOUSEEVENTF_WHEEL, 30), (MOUSEEVENTF_HWHEEL, 60)]
        );
        assert!(flags(wheel(0, 0), false).is_empty());
    }
}
