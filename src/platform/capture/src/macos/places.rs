// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Where displays are. macOS measures the desktop in points, of which a display
//! may have several pixels each, and each display its own number. Here, as on
//! other systems, it is measured in pixels: each display begins as many pixels
//! from the primary one as if all had the finest one's, so that none covers
//! another.

use std::ffi::c_void;

use objc2_core_foundation::{CFDictionary, CFString, CGPoint, CGRect};
use objc2_core_graphics::{
    CGDisplayBounds, CGDisplayCopyDisplayMode, CGDisplayMode, CGError, CGGetActiveDisplayList,
    CGMainDisplayID, CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo,
    CGWindowListOption, kCGWindowBounds,
};

use crate::{Display, Error, tell_apart};

/// More than anybody has.
const MOST: usize = 32;

/// A display and how it is measured.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub display: Display,
    /// What macOS calls it.
    pub raw: u32,
    /// Its corner, in points.
    pub at: (f64, f64),
    /// Pixels in a point.
    pub scale: f64,
}

impl Place {
    fn has(&self, x: i32, y: i32) -> bool {
        let d = &self.display;
        let (w, h) = (d.width.cast_signed(), d.height.cast_signed());
        (d.x..d.x + w).contains(&x) && (d.y..d.y + h).contains(&y)
    }

    /// A pixel of the desktop, in points.
    pub fn point(&self, x: i32, y: i32) -> (f64, f64) {
        let on = |v: i32, from: i32, at: f64| at + f64::from(v - from) / self.scale;
        (
            on(x, self.display.x, self.at.0),
            on(y, self.display.y, self.at.1),
        )
    }

    /// The display that has this pixel, or else the first.
    pub fn of_pixel(places: &[Self], x: i32, y: i32) -> Option<&Self> {
        places.iter().find(|p| p.has(x, y)).or(places.first())
    }

    /// A point, in pixels of this display; `None` if it is not on it.
    #[allow(clippy::cast_possible_truncation)]
    pub fn pixel(&self, at: CGPoint) -> Option<(i32, i32)> {
        let x = ((at.x - self.at.0) * self.scale).floor() as i32;
        let y = ((at.y - self.at.1) * self.scale).floor() as i32;
        let inside = |v: i32, most: u32| (0..most.cast_signed()).contains(&v);
        (inside(x, self.display.width) && inside(y, self.display.height)).then_some((x, y))
    }
}

/// What the system says of a display: its number, where it is in points, and
/// how many pixels it has.
struct Raw {
    id: u32,
    bounds: (f64, f64, f64, f64),
    pixels: (usize, usize),
}

fn raws() -> Result<Vec<Raw>, Error> {
    let mut ids = [0; MOST];
    let mut count = 0;
    // SAFETY: room for as many numbers as is said, and a place for how many.
    let done = unsafe { CGGetActiveDisplayList(32, ids.as_mut_ptr(), &raw mut count) };
    if done != CGError::Success {
        return Err(Error::Failed(format!(
            "the displays are not told: {done:?}"
        )));
    }
    let known = |id: &u32| {
        let CGRect { origin, size } = CGDisplayBounds(*id);
        let mode = CGDisplayCopyDisplayMode(*id);
        let mode = mode.as_deref();
        let pixels = (
            CGDisplayMode::pixel_width(mode),
            CGDisplayMode::pixel_height(mode),
        );
        Raw {
            id: *id,
            bounds: (origin.x, origin.y, size.width, size.height),
            pixels,
        }
    };
    let ids = ids.iter().take(count as usize);
    Ok(ids.map(known).filter(|r| r.bounds.2 >= 1.0).collect())
}

#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
fn arrange(raws: &[Raw], main: u32) -> Vec<Place> {
    let scale = |r: &Raw| {
        // Virtual ones may not say how many pixels they have.
        let scale = r.pixels.0 as f64 / r.bounds.2;
        if scale >= 1.0 { scale } else { 1.0 }
    };
    let finest = raws.iter().map(scale).fold(1.0, f64::max);
    let mut places: Vec<Place> = raws
        .iter()
        .map(|r| {
            let (x, y, w, h) = r.bounds;
            let scale = scale(r);
            let side = |points: f64| u32::try_from((points * scale).round() as i64).unwrap_or(0);
            Place {
                display: Display {
                    id: 0,
                    name: "Display".into(),
                    x: (x * finest).round() as i32,
                    y: (y * finest).round() as i32,
                    width: side(w),
                    height: side(h),
                    primary: r.id == main,
                },
                raw: r.id,
                at: (x, y),
                scale,
            }
        })
        .collect();
    places.sort_by_key(|p| (p.display.x, p.display.y));
    let known: Vec<String> = places.iter().map(|p| p.raw.to_string()).collect();
    let mut displays: Vec<Display> = places.iter().map(|p| p.display.clone()).collect();
    for (number, display) in (1..).zip(&mut displays) {
        display.name = format!("Display {number}");
    }
    tell_apart(&mut displays, &known);
    for (place, display) in places.iter_mut().zip(displays) {
        place.display = display;
    }
    places
}

/// All displays, from left to right.
pub fn places() -> Result<Vec<Place>, Error> {
    let places = arrange(&raws()?, CGMainDisplayID());
    if places.is_empty() {
        return Err(Error::Lost("there is no display".into()));
    }
    Ok(places)
}

/// The displays of the desktop this runs in.
pub fn displays() -> Result<Vec<Display>, Error> {
    Ok(places()?.into_iter().map(|p| p.display).collect())
}

/// 0 is the primary one.
pub fn place_of(id: u32) -> Result<Place, Error> {
    let mut all = places()?.into_iter();
    all.find(|p| p.display.id == id || id == 0 && p.display.primary)
        .ok_or_else(|| Error::Lost("there is no such display any more".into()))
}

/// How fine the display is that shows the middle of this.
pub fn scale_at(what: CGRect) -> f64 {
    let x = what.origin.x + what.size.width / 2.0;
    let y = what.origin.y + what.size.height / 2.0;
    let all = places().unwrap_or_default();
    let on = all.iter().find(|p| p.pixel(CGPoint { x, y }).is_some());
    on.map_or(1.0, |p| p.scale)
}

/// A window's size in pixels; `None` if there is none any more.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub fn window_size(id: u32, scale: f64) -> Option<(u32, u32)> {
    let one = CGWindowListOption::OptionIncludingWindow;
    let all = CGWindowListCopyWindowInfo(one, id)?;
    if all.count() == 0 {
        return None;
    }
    // SAFETY: there is a first one, and it is a dictionary with texts as keys.
    let about = unsafe {
        &*all
            .value_at_index(0)
            .cast::<CFDictionary<CFString, c_void>>()
    };
    // SAFETY: one of the system's own names.
    let bounds: &CFString = unsafe { kCGWindowBounds };
    let mut value = std::ptr::null();
    // SAFETY: a live key, and a place for the value, which is a dictionary that
    // describes a rectangle.
    let rect = unsafe {
        if !about
            .as_opaque()
            .value_if_present(std::ptr::from_ref(bounds).cast(), &raw mut value)
        {
            return None;
        }
        let mut rect = CGRect::ZERO;
        let bounds = value.cast::<CFDictionary>().as_ref();
        CGRectMakeWithDictionaryRepresentation(bounds, &raw mut rect).then_some(rect)?
    };
    let side = |points: f64| (points * scale).round() as u32;
    let size = (side(rect.size.width), side(rect.size.height));
    (size.0 > 0 && size.1 > 0).then_some(size)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn two() -> Vec<Place> {
        let raw = |id, bounds, pixels| Raw { id, bounds, pixels };
        let raws = [
            // A Mac's own, with two pixels to a point, and one that has one.
            raw(1, (0.0, 0.0, 1512.0, 982.0), (3024, 1964)),
            raw(7, (-1920.0, -98.0, 1920.0, 1080.0), (1920, 1080)),
        ];
        arrange(&raws, 1)
    }

    #[test]
    fn displays_do_not_cover_each_other() {
        let places = two();
        let d: Vec<_> = places.iter().map(|p| &p.display).collect();
        assert_eq!((d[0].x, d[0].y, d[0].width), (-3840, -196, 1920));
        assert_eq!((d[1].x, d[1].y, d[1].width), (0, 0, 3024));
        assert!(d[1].primary && !d[0].primary && d[0].id != d[1].id);
    }

    #[test]
    fn a_pixel_is_a_point_and_back() {
        let places = two();
        for (x, y) in [(0, 0), (3023, 1963), (-3840, -196), (-1921, 883)] {
            let place = Place::of_pixel(&places, x, y).unwrap();
            let (px, py) = place.point(x, y);
            let on = place.pixel(CGPoint { x: px, y: py }).unwrap();
            assert_eq!((place.display.x + on.0, place.display.y + on.1), (x, y));
        }
        let mac = Place::of_pixel(&places, 1512, 982).unwrap();
        assert_eq!(mac.point(1512, 982), (756.0, 491.0));
        // Between them there is nothing: the first takes it.
        assert_eq!(Place::of_pixel(&places, -1000, 0), places.first());
    }
}
