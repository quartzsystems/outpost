// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Every key while a window shows a device. Those that macOS gives to a program
//! are taken before its menus see them, for which nobody has to be asked. Those
//! that macOS keeps, such as Command+Tab, only come to programs that somebody
//! allowed it, under Accessibility in System Settings.
//!
//! All of this is on the program's first thread.

#![allow(unsafe_code)]

use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    ptr::NonNull,
    rc::Rc,
    time::{Duration, Instant},
};

use block2::RcBlock;
use objc2::{
    MainThreadMarker,
    rc::{Retained, Weak},
    runtime::AnyObject,
};
use objc2_app_kit::{NSApplication, NSEvent, NSEventMask, NSEventType, NSView, NSWindow};
use objc2_core_foundation::{
    CFMachPort, CFRetained, CFRunLoop, CFRunLoopSource, kCFRunLoopCommonModes,
};
use objc2_core_graphics::{
    CGEvent, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement, CGEventTapProxy,
    CGEventType,
};
use objc2_foundation::{NSString, NSUserDefaults};

use crate::{Display, Error, Held, Pressed, Q};

/// How often it is looked whether it is allowed by now.
const ASK_EVERY: Duration = Duration::from_secs(1);
const KEEPS: &str = "macOS keeps some keys, such as Command+Tab, until you allow Outpost Viewer \
                     under Accessibility in System Settings.";
/// Under this name macOS remembers for us that somebody was asked.
const ASKED: &str = "AskedForKeys";

const CAPS_LOCK: u16 = 0x39;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn LMGetKbdType() -> u8;
    fn KBGetLayoutType(kind: i16) -> u32;
}

/// Whether the keyboard that was used last has a key beside the left Shift.
fn is_iso() -> bool {
    // SAFETY: both only take and return numbers.
    let kind = unsafe { KBGetLayoutType(LMGetKbdType().into()) };
    kind == u32::from_be_bytes(*b"ISO ")
}

/// With such a keyboard macOS exchanges the names of that key and the one left of
/// 1. Here each goes by its place.
fn in_place(key: u16, is_iso: bool) -> u16 {
    match key {
        0x0a if is_iso => 0x32,
        0x32 if is_iso => 0x0a,
        key => key,
    }
}

struct Inside {
    window: Weak<NSWindow>,
    held: RefCell<Held>,
    tell: Box<dyn Fn(Pressed)>,
    taken: Cell<bool>,
    /// The way to the keys that macOS keeps, while it is there.
    tap: RefCell<Option<Tap>>,
}

struct Tap {
    port: CFRetained<CFMachPort>,
    source: CFRetained<CFRunLoopSource>,
}

/// All keys, for one window, while they are taken.
pub struct Keyboard {
    inside: Rc<Inside>,
    monitor: RefCell<Option<Retained<AnyObject>>>,
    looked: Cell<Option<Instant>>,
}

impl Inside {
    /// Whether the window has the keyboard, and it is the device's.
    fn is_theirs(&self, main: MainThreadMarker) -> bool {
        let is = self.taken.get()
            && NSApplication::sharedApplication(main).isActive()
            && self.window.load().is_some_and(|w| w.isKeyWindow());
        if !is {
            // Whoever is told that the window was left lets go of them.
            self.held.borrow_mut().leave();
        }
        is
    }

    /// Whether the event was for the device, and nobody else is to have it.
    fn hear(&self, event: &NSEvent) -> bool {
        let Some(main) = MainThreadMarker::new() else {
            return false;
        };
        if !self.is_theirs(main) {
            return false;
        }
        let key = in_place(event.keyCode(), is_iso());
        let Some((code, extended)) = input::scan_code(key) else {
            // Such as Fn: it is for this keyboard alone.
            return false;
        };
        let downs = match event.r#type() {
            NSEventType::KeyDown => vec![true],
            NSEventType::KeyUp => vec![false],
            // For macOS this is a state, which each press changes.
            NSEventType::FlagsChanged if key == CAPS_LOCK => vec![true, false],
            NSEventType::FlagsChanged => {
                // Which of two that do the same, too.
                let own = input::adds(key) & 0xffff;
                vec![event.modifierFlags().0 as u64 & own != 0]
            }
            _ => return false,
        };
        let is_letter = matches!(event.r#type(), NSEventType::KeyDown);
        let is_q = is_letter
            && event
                .charactersIgnoringModifiers()
                .is_some_and(|c| c.to_string().eq_ignore_ascii_case("q"));
        for down in downs {
            let letter = if is_q { Q } else { 0 };
            let pressed = self.held.borrow_mut().key(code, extended, down, letter);
            match pressed {
                Some(pressed) => (self.tell)(pressed),
                // Pressed before the window was entered.
                None => return false,
            }
        }
        true
    }
}

/// # Safety
///
/// As the system calls it, on the first thread: with a live event, and the
/// [`Inside`] of a keyboard that is there.
unsafe extern "C-unwind" fn tapped(
    _: CGEventTapProxy,
    kind: CGEventType,
    event: NonNull<CGEvent>,
    inside: *mut c_void,
) -> *mut CGEvent {
    // SAFETY: as is asked for.
    let (inside, live) = unsafe { (&*inside.cast::<Inside>(), event.as_ref()) };
    if kind == CGEventType::TapDisabledByTimeout || kind == CGEventType::TapDisabledByUserInput {
        // It took too long once: it begins again.
        if let Some(tap) = &*inside.tap.borrow() {
            CGEvent::tap_enable(&tap.port, true);
        }
        return event.as_ptr();
    }
    let known = NSEvent::eventWithCGEvent(live);
    if known.is_some_and(|e| inside.hear(&e)) {
        std::ptr::null_mut()
    } else {
        event.as_ptr()
    }
}

impl Tap {
    /// `None` unless it is allowed.
    fn new(inside: &Rc<Inside>) -> Option<Self> {
        let bit = |kind: CGEventType| 1u64 << kind.0;
        let keys = bit(CGEventType::KeyDown) | bit(CGEventType::KeyUp);
        let keys = keys | bit(CGEventType::FlagsChanged);
        // SAFETY: the callback is as the system wants it and runs on the first thread,
        // whose loop it is given to; what it is given is there for longer than the
        // tap, which `Keyboard` ends first.
        unsafe {
            let port = CGEvent::tap_create(
                CGEventTapLocation::SessionEventTap,
                CGEventTapPlacement::HeadInsertEventTap,
                CGEventTapOptions::Default,
                keys,
                Some(tapped),
                Rc::as_ptr(inside).cast_mut().cast(),
            )?;
            let source = CFMachPort::new_run_loop_source(None, Some(&port), 0)?;
            CFRunLoop::main()?.add_source(Some(&source), kCFRunLoopCommonModes);
            CGEvent::tap_enable(&port, true);
            Some(Self { port, source })
        }
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        CGEvent::tap_enable(&self.port, false);
        self.source.invalidate();
        self.port.invalidate();
    }
}

impl Keyboard {
    /// `window` is its handle. `tell` hears of all keys while they are taken and
    /// the window has the keyboard.
    pub fn new(
        _display: Display,
        window: isize,
        tell: impl Fn(Pressed) + Send + 'static,
    ) -> Result<Self, Error> {
        let none = || Error("there is no window".into());
        MainThreadMarker::new().ok_or_else(none)?;
        // SAFETY: the address of a view of this program, which is there, and this is
        // the thread that windows belong to.
        let view = unsafe { (window as *const NSView).as_ref() }.ok_or_else(none)?;
        let window = view.window().ok_or_else(none)?;
        Ok(Self {
            inside: Rc::new(Inside {
                window: Weak::from_retained(&window),
                held: RefCell::default(),
                tell: Box::new(tell),
                taken: Cell::new(false),
                tap: RefCell::new(None),
            }),
            monitor: RefCell::new(None),
            looked: Cell::new(None),
        })
    }

    /// What does not come any more is begun again by itself.
    pub fn is_deaf(&self) -> bool {
        false
    }

    /// Takes them, or gives them back.
    pub fn take(&self, taken: bool) {
        if self.inside.taken.replace(taken) == taken {
            return;
        }
        if !taken {
            self.end();
            if self.inside.held.borrow_mut().leave() {
                (self.inside.tell)(Pressed::Left);
            }
            return;
        }
        let inside = self.inside.clone();
        let hear = RcBlock::new(move |event: NonNull<NSEvent>| {
            // SAFETY: a live event for as long as this runs.
            let live = unsafe { event.as_ref() };
            if inside.hear(live) {
                std::ptr::null_mut()
            } else {
                event.as_ptr()
            }
        });
        let keys = NSEventMask::KeyDown | NSEventMask::KeyUp | NSEventMask::FlagsChanged;
        // SAFETY: the block returns the event it was given, or none.
        let monitor = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(keys, &hear) };
        self.monitor.replace(monitor);
        if !input::may_act() {
            ask_once();
        }
        self.tap();
    }

    /// Has the keys that macOS keeps come as well, once that is allowed.
    fn tap(&self) {
        let is_there = self.inside.tap.borrow().is_some();
        let is_due = self.looked.get().is_none_or(|l| l.elapsed() > ASK_EVERY);
        if is_there || !is_due {
            return;
        }
        self.looked.set(Some(Instant::now()));
        if input::may_act() {
            let tap = Tap::new(&self.inside);
            self.inside.tap.replace(tap);
        }
    }

    fn end(&self) {
        self.inside.tap.replace(None);
        self.looked.set(None);
        if let Some(monitor) = self.monitor.take() {
            // SAFETY: what adding it returned, which is taken away once.
            unsafe { NSEvent::removeMonitor(&monitor) };
        }
    }

    /// Whether they were asked for, and not given back since.
    pub fn taken(&self) -> bool {
        self.inside.taken.get()
    }

    /// Why macOS keeps some although they are taken.
    pub fn kept(&self) -> Option<&'static str> {
        if self.taken() {
            self.tap();
        }
        self.inside.tap.borrow().is_none().then_some(KEEPS)
    }
}

impl Drop for Keyboard {
    fn drop(&mut self) {
        self.end();
    }
}

/// Has macOS ask for Accessibility, the first time ever only.
fn ask_once() {
    let known = NSUserDefaults::standardUserDefaults();
    let asked = NSString::from_str(ASKED);
    if !known.boolForKey(&asked) {
        known.setBool_forKey(true, &asked);
        input::ask_to_act();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_keys_are_where_they_are_on_each_keyboard() {
        assert_eq!([in_place(0x0a, true), in_place(0x32, true)], [0x32, 0x0a]);
        assert_eq!([in_place(0x0a, false), in_place(0x32, false)], [0x0a, 0x32]);
        assert_eq!(in_place(0x00, true), 0x00);
    }
}
