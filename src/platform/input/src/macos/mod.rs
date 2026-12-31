// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Mouse and keyboard of a Mac, through the events that Core Graphics takes from
//! programs that somebody allowed that, under Accessibility in System Settings.

#![allow(unsafe_code)]

pub mod ax;
mod codes;
mod lock;

use std::{
    collections::BTreeSet,
    thread::sleep,
    time::{Duration, Instant},
};

use capture::Place;
use objc2_application_services::AXIsProcessTrustedWithOptions;
use objc2_core_foundation::{
    CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint, kCFBooleanTrue,
};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation,
    CGEventType, CGMouseButton, CGPreflightPostEventAccess, CGScrollEventUnit,
    CGSessionCopyCurrentDictionary,
};
use objc2_io_kit::{
    IOHIDGetModifierLockState, IOHIDSetModifierLockState, IOObjectRelease,
    IOPMAssertionDeclareUserActivity, IOPMUserActiveType, IOServiceClose,
    IOServiceGetMatchingService, IOServiceMatching, IOServiceOpen, kIOHIDCapsLockState,
    kIOHIDParamConnectType, kIOHIDSystemClass,
};

use self::codes::key_code;
pub use self::{
    codes::{adds, scan_code},
    lock::lock_screen,
};
use crate::{Act, Button, Error, Input};

/// Displays do not move that often.
const PLACES_LAST: Duration = Duration::from_millis(500);
/// Whether it is allowed is asked so often as long as it is not.
const ASK_EVERY: Duration = Duration::from_secs(1);
/// So many points are scrolled with a notch of a wheel, of 120.
const PER_NOTCH: i32 = 40;
/// So near in points is the same place, for clicks that follow each other.
const NEAR: f64 = 4.0;

const CAPS_LOCK: u16 = 0x39;
const RETURN: u16 = 0x24;
const TAB: u16 = 0x30;

/// Why there is no blocking here.
const NO_BLOCK: &str = "macOS lets what is typed at the device through wherever a password is \
                        asked for, so its keyboard cannot be blocked reliably.";
/// What everybody is told who may not.
const NOT_ALLOWED: &str = "Accessibility is not allowed on this Mac";

/// Whether this program may use the mouse and the keyboard. Asks nobody.
pub fn may_act() -> bool {
    CGPreflightPostEventAccess()
}

/// Has the system put this program into its list and say so to whoever is there.
/// Whether it may already.
pub fn ask_to_act() -> bool {
    let key = CFString::from_static_str("AXTrustedCheckOptionPrompt");
    // SAFETY: a name of the system's, which is there for good.
    let yes: Option<&CFBoolean> = unsafe { kCFBooleanTrue };
    let options = yes.map(|yes| CFDictionary::<CFString, CFBoolean>::from_slices(&[&key], &[yes]));
    // SAFETY: a dictionary as the system describes it.
    unsafe { AXIsProcessTrustedWithOptions(options.as_deref().map(CFDictionary::as_opaque)) }
}

pub fn can_block() -> Result<(), Error> {
    Err(Error(NO_BLOCK.into()))
}

/// The desktop this runs in.
pub struct Mac {
    source: Option<CFRetained<CGEventSource>>,
    places: Vec<Place>,
    looked: Option<Instant>,
    allowed: Option<bool>,
    asked: Option<Instant>,
    /// macOS' numbers of what is held.
    keys: BTreeSet<u16>,
    buttons: BTreeSet<Button>,
    /// The last click: with what, where, when, and the how many-th it was.
    clicked: Option<(Button, CGPoint, Instant, i64)>,
    /// What does not make a point yet, down the page and across.
    turned: [i32; 2],
}

// SAFETY: an event source is only a table that Core Graphics keeps, which any
// thread may use, one at a time.
unsafe impl Send for Mac {}

fn failed() -> Error {
    Error("macOS made no event".into())
}

fn at() -> CGPoint {
    CGEvent::location(CGEvent::new(None).as_deref())
}

impl Mac {
    /// All that it does carries this mark.
    pub fn with(mark: usize) -> Self {
        let source = CGEventSource::new(CGEventSourceStateID::Private);
        CGEventSource::set_user_data(source.as_deref(), i64::try_from(mark).unwrap_or(0));
        // Whoever is at the device goes on with the mouse at once.
        CGEventSource::set_local_events_suppression_interval(source.as_deref(), 0.0);
        let mut this = Self {
            source,
            places: Vec::new(),
            looked: None,
            allowed: None,
            asked: None,
            keys: BTreeSet::new(),
            buttons: BTreeSet::new(),
            clicked: None,
            turned: [0; 2],
        };
        if this.may() {
            this.let_go();
        }
        this
    }

    /// Of what whoever acted before still holds: macOS does not do that when a
    /// program is gone all of a sudden.
    fn let_go(&mut self) {
        let state = CGEventSourceStateID::CombinedSessionState;
        for key in (0..0x80).filter(|k| *k != CAPS_LOCK) {
            if CGEventSource::key_state(state, key) {
                let _ = self.key(key, false);
            }
        }
        for button in [Button::Left, Button::Right, Button::Middle] {
            if CGEventSource::button_state(state, number(button)) {
                let _ = self.button(button, false);
            }
        }
    }

    fn may(&mut self) -> bool {
        let is_due = self.asked.is_none_or(|a| a.elapsed() > ASK_EVERY);
        if self.allowed != Some(true) && is_due {
            self.asked = Some(Instant::now());
            self.allowed = Some(may_act());
        }
        self.allowed == Some(true)
    }

    /// A pixel of the desktop, in points.
    fn point(&mut self, x: i32, y: i32) -> Result<CGPoint, Error> {
        if self.looked.is_none_or(|l| l.elapsed() > PLACES_LAST) {
            self.places = capture::places().map_err(|e| Error(e.to_string()))?;
            self.looked = Some(Instant::now());
        }
        let place = Place::of_pixel(&self.places, x, y).ok_or_else(failed)?;
        let (x, y) = place.point(x, y);
        Ok(CGPoint { x, y })
    }

    fn post(&self, event: Option<CFRetained<CGEvent>>) -> Result<(), Error> {
        let event = event.ok_or_else(failed)?;
        let own = CGEvent::flags(Some(&event)).0 & !ALL;
        let held = self.keys.iter().fold(0, |all, key| all | adds(*key));
        let locked = CGEventSource::flags_state(CGEventSourceStateID::HIDSystemState)
            & CGEventFlags::MaskAlphaShift;
        CGEvent::set_flags(Some(&event), CGEventFlags(own | held | locked.0));
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
        Ok(())
    }

    fn mouse(&self, kind: CGEventType, to: CGPoint, button: Button) -> Result<(), Error> {
        let event = CGEvent::new_mouse_event(self.source.as_deref(), kind, to, number(button));
        if let Some((with, _, _, count)) = self.clicked
            && kind != CGEventType::MouseMoved
            && with == button
        {
            let field = CGEventField::MouseEventClickState;
            CGEvent::set_integer_value_field(event.as_deref(), field, count);
        }
        self.post(event)
    }

    fn button(&mut self, button: Button, down: bool) -> Result<(), Error> {
        let to = at();
        if down {
            self.buttons.insert(button);
            // The system leaves it to the driver to know a double click.
            let again = objc2_app_kit::NSEvent::doubleClickInterval();
            let count = match self.clicked {
                Some((with, before, when, count))
                    if with == button
                        && when.elapsed().as_secs_f64() < again
                        && (before.x - to.x).abs() < NEAR
                        && (before.y - to.y).abs() < NEAR =>
                {
                    count + 1
                }
                _ => 1,
            };
            self.clicked = Some((button, to, Instant::now(), count));
        } else {
            self.buttons.remove(&button);
        }
        let kind = match (button, down) {
            (Button::Left, true) => CGEventType::LeftMouseDown,
            (Button::Left, false) => CGEventType::LeftMouseUp,
            (Button::Right, true) => CGEventType::RightMouseDown,
            (Button::Right, false) => CGEventType::RightMouseUp,
            (_, true) => CGEventType::OtherMouseDown,
            (_, false) => CGEventType::OtherMouseUp,
        };
        self.mouse(kind, to, button)
    }

    fn key(&mut self, key: u16, down: bool) -> Result<(), Error> {
        if down {
            self.keys.insert(key);
        } else {
            self.keys.remove(&key);
        }
        self.post(CGEvent::new_keyboard_event(
            self.source.as_deref(),
            key,
            down,
        ))
    }

    /// Types a character by what it is, whatever the keyboard's layout.
    fn character(&self, c: char) -> Result<(), Error> {
        let mut units = [0; 2];
        let units = c.encode_utf16(&mut units);
        for down in [true, false] {
            let event = CGEvent::new_keyboard_event(self.source.as_deref(), 0, down);
            // SAFETY: a live event, and as many units as is said, which are copied.
            unsafe {
                CGEvent::keyboard_set_unicode_string(
                    event.as_deref(),
                    units.len() as _,
                    units.as_ptr(),
                );
            }
            self.post(event)?;
        }
        Ok(())
    }
}

/// Of what is held with a key, all but Caps Lock.
const ALL: u64 = 0x1e_ffff & !0x1_0000;

/// macOS' number for a button.
fn number(button: Button) -> CGMouseButton {
    CGMouseButton(match button {
        Button::Left => 0,
        Button::Right => 1,
        Button::Middle => 2,
        Button::Back => 3,
        Button::Forward => 4,
    })
}

/// How many points are scrolled once so much has been turned.
fn points(turned: &mut i32, by: i32) -> i32 {
    if by.signum() * turned.signum() < 0 {
        *turned = 0;
    }
    *turned += by * PER_NOTCH;
    let points = *turned / 120;
    *turned %= 120;
    points
}

/// Turns Caps Lock on or off: for macOS that is no key but a state.
fn turn_caps_lock() -> Result<(), Error> {
    let check = |status: i32| {
        if status == 0 {
            Ok(())
        } else {
            Err(Error(format!("Caps Lock: macOS says {status:x}")))
        }
    };
    // SAFETY: the system's own names, places for what is opened and told, and what
    // was opened is given back.
    unsafe {
        let which = IOServiceMatching(kIOHIDSystemClass.as_ptr());
        // It takes the dictionary with it.
        let service = IOServiceGetMatchingService(0, which.map(|w| CFRetained::cast_unchecked(w)));
        if service == 0 {
            return Err(failed());
        }
        let mut hid = 0;
        #[allow(deprecated)]
        let opened = IOServiceOpen(
            service,
            libc::mach_task_self(),
            kIOHIDParamConnectType,
            &raw mut hid,
        );
        IOObjectRelease(service);
        check(opened)?;
        let mut on = false;
        let which = kIOHIDCapsLockState.cast_signed();
        let done = check(IOHIDGetModifierLockState(hid, which, &raw mut on))
            .and_then(|()| check(IOHIDSetModifierLockState(hid, which, !on)));
        IOServiceClose(hid);
        done
    }
}

/// Has the displays light up, as if somebody had touched something.
fn wake() {
    let mut id = 0;
    let name = CFString::from_static_str("Outpost");
    // SAFETY: a name, and a place for a number, which is of no use to us: it ends
    // by itself.
    unsafe {
        IOPMAssertionDeclareUserActivity(Some(&name), IOPMUserActiveType::Local, &raw mut id);
    }
}

impl Input for Mac {
    fn act(&mut self, act: Act) -> Result<(), Error> {
        if !self.may() {
            return Err(Error(NOT_ALLOWED.into()));
        }
        match act {
            Act::Move { x, y } => {
                let to = self.point(x, y)?;
                // While a button is held it is another thing.
                let held = self.buttons.first().copied();
                let kind = match held {
                    None => CGEventType::MouseMoved,
                    Some(Button::Left) => CGEventType::LeftMouseDragged,
                    Some(Button::Right) => CGEventType::RightMouseDragged,
                    Some(_) => CGEventType::OtherMouseDragged,
                };
                self.mouse(kind, to, held.unwrap_or(Button::Left))
            }
            Act::Button { button, down } => self.button(button, down),
            Act::Wheel {
                vertical,
                horizontal,
            } => {
                let down = points(&mut self.turned[0], vertical);
                // More than 0 is to the left here.
                let across = -points(&mut self.turned[1], horizontal);
                if (down, across) == (0, 0) {
                    return Ok(());
                }
                self.post(CGEvent::new_scroll_wheel_event2(
                    self.source.as_deref(),
                    CGScrollEventUnit::Pixel,
                    2,
                    down,
                    across,
                    0,
                ))
            }
            Act::Key {
                code,
                extended,
                down,
            } => match key_code(code, extended) {
                Some(CAPS_LOCK) if down => turn_caps_lock(),
                Some(CAPS_LOCK) | None => Ok(()),
                Some(key) => self.key(key, down),
            },
            Act::Stir => {
                wake();
                self.mouse(CGEventType::MouseMoved, at(), Button::Left)
            }
            Act::Type(c) => match c {
                '\n' | '\r' | '\t' => {
                    let key = if c == '\t' { TAB } else { RETURN };
                    self.key(key, true)?;
                    self.key(key, false)
                }
                c => {
                    let done = self.character(c);
                    // Programs lose some of what comes all at once.
                    sleep(Duration::from_millis(1));
                    done
                }
            },
        }
    }

    fn block(&mut self, on: bool) -> Result<(), Error> {
        if on { can_block() } else { Ok(()) }
    }

    fn is_blocked(&mut self) -> bool {
        false
    }
}

/// What is known of the session this runs in.
fn session(name: &str) -> Option<bool> {
    let about = CGSessionCopyCurrentDictionary()?;
    // SAFETY: the system describes it with texts as names.
    let about = unsafe { CFRetained::cast_unchecked::<CFDictionary<CFString, CFType>>(about) };
    let value = about.get(&CFString::from_str(name))?;
    if let Some(is) = value.downcast_ref::<CFBoolean>() {
        return Some(is.as_bool());
    }
    let number = value.downcast_ref::<CFNumber>()?;
    number.as_i64().map(|n| n != 0)
}

/// Whether the login window or the lock screen is there, which have the keyboard
/// to themselves.
pub fn is_locked() -> bool {
    session("CGSSessionScreenIsLocked") == Some(true)
        || session("kCGSessionLoginDoneKey") == Some(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wheel_scrolls_by_points() {
        let mut turned = 0;
        assert_eq!(points(&mut turned, 120), PER_NOTCH);
        assert_eq!(points(&mut turned, -240), -2 * PER_NOTCH);
        let slowly: i32 = (0..120).map(|_| points(&mut turned, 1)).sum();
        assert_eq!(slowly, PER_NOTCH);
        // The other way begins anew.
        assert_eq!(points(&mut turned, 2), 0);
        assert_eq!(points(&mut turned, -3), -1);
    }

    #[test]
    fn blocking_is_not_offered_and_says_why() {
        assert!(can_block().is_err_and(|e| e.0.contains("password")));
    }
}
