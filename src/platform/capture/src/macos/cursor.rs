// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Where the pointer is and what it looks like. It is left out of the pictures.

use std::time::{Duration, Instant};

use objc2_app_kit::{NSCursor, NSImage};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGEvent, CGImageAlphaInfo, kCGColorSpaceSRGB,
};

use super::places::Place;
use crate::{Cursor, Shape};

/// Its looks are compared as often as this.
const LOOK_EVERY: Duration = Duration::from_millis(80);
/// Somebody who does not see well has a large one; larger than this nobody.
const LARGEST: u32 = 512;

pub struct Pointer {
    scale: f64,
    at: Option<Cursor>,
    shape: Option<Shape>,
    looked: Option<Instant>,
}

impl Pointer {
    pub fn new(scale: f64) -> Self {
        Self {
            scale,
            at: None,
            shape: None,
            looked: None,
        }
    }

    /// What is new about it.
    pub fn look(&mut self, on: &Place) -> (Option<Cursor>, Option<Shape>) {
        let at = CGEvent::new(None).map(|e| CGEvent::location(Some(&e)));
        let at = at.and_then(|at| on.pixel(at));
        let (x, y) = at.unwrap_or_default();
        let cursor = Cursor {
            x,
            y,
            visible: at.is_some(),
        };
        let moved = (self.at != Some(cursor)).then_some(cursor);
        self.at = Some(cursor);
        let is_due = self.looked.is_none_or(|l| l.elapsed() > LOOK_EVERY);
        if !cursor.visible || !is_due {
            return (moved, None);
        }
        self.looked = Some(Instant::now());
        let shape = objc2::rc::autoreleasepool(|_| shape(self.scale));
        let new = shape.filter(|s| self.shape.as_ref() != Some(s));
        if new.is_some() {
            self.shape.clone_from(&new);
        }
        (moved, new)
    }
}

#[allow(deprecated, clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn shape(scale: f64) -> Option<Shape> {
    // Of whatever program shows it.
    let cursor = NSCursor::currentSystemCursor()?;
    let (image, hot) = (cursor.image(), cursor.hotSpot());
    let size = image.size();
    let side = |points: f64| (points * scale).round() as u32;
    let (width, height) = (side(size.width), side(size.height));
    if width == 0 || height == 0 || width > LARGEST || height > LARGEST {
        return None;
    }
    Some(Shape {
        width,
        height,
        hot_x: side(hot.x.max(0.0)).min(width - 1),
        hot_y: side(hot.y.max(0.0)).min(height - 1),
        rgba: drawn(&image, width, height)?,
    })
}

/// An image of this size, its colors not multiplied.
fn drawn(image: &NSImage, width: u32, height: u32) -> Option<Vec<u8>> {
    let whole = CGRect {
        origin: CGPoint::ZERO,
        size: CGSize {
            width: width.into(),
            height: height.into(),
        },
    };
    let mut place = whole;
    // SAFETY: a place for where it would be drawn, and nothing else is wanted.
    let image = unsafe { image.CGImageForProposedRect_context_hints(&raw mut place, None, None)? };
    let mut rgba = vec![0; width as usize * height as usize * 4];
    // SAFETY: the name is the system's own, and the context is gone before the
    // bytes it draws into are used.
    unsafe {
        let space = CGColorSpace::with_name(Some(kCGColorSpaceSRGB))?;
        let context = CGBitmapContextCreate(
            rgba.as_mut_ptr().cast(),
            width as usize,
            height as usize,
            8,
            width as usize * 4,
            Some(&space),
            CGImageAlphaInfo::PremultipliedLast.0,
        )?;
        CGContext::draw_image(Some(&context), whole, Some(&image));
    }
    for [r, g, b, a] in rgba.as_chunks_mut::<4>().0 {
        if *a > 0 {
            let whole = |v: u8| (u32::from(v) * 255 / u32::from(*a)).min(255) as u8;
            [*r, *g, *b] = [whole(*r), whole(*g), whole(*b)];
        }
    }
    Some(rgba)
}
