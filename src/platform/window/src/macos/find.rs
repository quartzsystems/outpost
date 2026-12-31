// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Where windows and the pointer are. Those of another program are for tests
//! that use one by hand.

#![allow(unsafe_code)]

use capture::Place;
use objc2_app_kit::{NSView, NSWorkspace};
use objc2_core_foundation::{
    CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect,
};
use objc2_core_graphics::{
    CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo, CGWindowListOption,
    kCGWindowBounds, kCGWindowLayer, kCGWindowName, kCGWindowOwnerName, kCGWindowOwnerPID,
};

/// Where the pointer is in this window's content, in pixels.
#[allow(clippy::cast_possible_truncation)]
pub fn pointer_in(window: isize) -> Option<(i32, i32)> {
    objc2::MainThreadMarker::new()?;
    // SAFETY: the address of a view of this program, which is there for as long as
    // its window, and this is the thread that windows belong to.
    let view = unsafe { (window as *const NSView).as_ref() }?;
    let window = view.window()?;
    let at = view.convertPoint_fromView(window.mouseLocationOutsideOfEventStream(), None);
    let (scale, height) = (window.backingScaleFactor(), view.bounds().size.height);
    let y = if view.isFlipped() {
        at.y
    } else {
        height - at.y
    };
    Some(((at.x * scale) as i32, (y * scale) as i32))
}

/// A window as people see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub title: String,
    /// The name of its program.
    pub class: String,
    pub process: u32,
    /// With its title, in pixels of the desktop.
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    /// It has the keyboard.
    pub in_front: bool,
}

type About = CFDictionary<CFString, CFType>;

fn number(about: &About, name: &CFString) -> Option<i64> {
    about.get(name)?.downcast_ref::<CFNumber>()?.as_i64()
}

fn text(about: &About, name: &CFString) -> String {
    let text = about.get(name);
    let text = text.as_ref().and_then(|t| t.downcast_ref::<CFString>());
    // Titles of other programs are only told to those that may see the screen.
    text.map(ToString::to_string).unwrap_or_default()
}

/// All of the desktop's, the topmost first.
#[allow(clippy::cast_possible_truncation)]
fn all() -> Vec<Found> {
    let which = CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    let Some(list) = CGWindowListCopyWindowInfo(which, 0) else {
        return Vec::new();
    };
    // SAFETY: the system describes each with a dictionary, with texts as names.
    let list = unsafe { CFRetained::cast_unchecked::<CFArray<About>>(list) };
    let front = NSWorkspace::sharedWorkspace().frontmostApplication();
    let mut front = front.map(|a| a.processIdentifier());
    let places = capture::places().unwrap_or_default();
    // SAFETY: the system's own names.
    let (layer, bounds, name, owner, process) = unsafe {
        (
            kCGWindowLayer,
            kCGWindowBounds,
            kCGWindowName,
            kCGWindowOwnerName,
            kCGWindowOwnerPID,
        )
    };
    let about = |about: CFRetained<About>| {
        // Menus, the Dock and the like are on others.
        if number(&about, layer) != Some(0) {
            return None;
        }
        let process = i32::try_from(number(&about, process)?).ok()?;
        let bounds = about.get(bounds)?;
        let mut at = CGRect::ZERO;
        // SAFETY: a dictionary that describes a rectangle, and a place for it.
        let known =
            unsafe { CGRectMakeWithDictionaryRepresentation(bounds.downcast_ref(), &raw mut at) };
        let corner = at.origin;
        let place = places.iter().find(|p| p.pixel(corner).is_some());
        let place = place.or(places.first()).filter(|_| known)?;
        let (x, y) = pixel(place, corner);
        let side = |points: f64| (points * place.scale).round() as i32;
        // The topmost of that program is the one with the keyboard.
        let in_front = front.take_if(|f| *f == process).is_some();
        Some(Found {
            title: text(&about, name),
            class: text(&about, owner),
            process: process.cast_unsigned(),
            x,
            y,
            width: side(at.size.width),
            height: side(at.size.height),
            in_front,
        })
    };
    list.iter().filter_map(about).collect()
}

/// Also of one that is not on this display.
#[allow(clippy::cast_possible_truncation)]
fn pixel(on: &Place, at: CGPoint) -> (i32, i32) {
    let x = ((at.x - on.at.0) * on.scale).round() as i32;
    let y = ((at.y - on.at.1) * on.scale).round() as i32;
    (on.display.x + x, on.display.y + y)
}

/// The windows of a process, the topmost first.
pub fn windows_of(process: u32) -> Vec<Found> {
    let all = all().into_iter();
    all.filter(|w| w.process == process).collect()
}

/// The one that has the keyboard, whosever it is.
pub fn in_front() -> Option<Found> {
    all().into_iter().find(|w| w.in_front)
}

impl Found {
    /// macOS leaves other programs' windows to them.
    pub fn put(&self, _place: Option<(i32, i32, i32, i32)>) -> bool {
        false
    }
}
