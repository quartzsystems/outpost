// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Where the picture is in the window, and where the pointer is in the
//! picture. All in the window's pixels.

/// How large the picture is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Zoom {
    /// As large as the window has room for.
    #[default]
    Fit,
    /// Of its own size.
    Percent(u16),
}

pub const STEPS: [u16; 5] = [50, 75, 100, 150, 200];

impl Zoom {
    /// The next larger step, or the next smaller; `now` is the present scale.
    #[must_use]
    pub fn step(self, larger: bool, now: f32) -> Self {
        let now = match self {
            Self::Fit => now * 100.0,
            Self::Percent(p) => f32::from(p),
        };
        let next = if larger {
            STEPS.iter().find(|s| f32::from(**s) > now + 0.5)
        } else {
            STEPS.iter().rev().find(|s| f32::from(**s) < now - 0.5)
        };
        next.map_or(self, |s| Self::Percent(*s))
    }
}

/// A part of the window.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// Where the picture is, and how large it is shown.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Placed {
    pub at: Area,
    pub scale: f32,
    size: (u32, u32),
}

/// Along one side: in the middle if there is room, or as far along as the
/// pointer is, so that every edge can be reached.
fn along(start: f32, room: f32, needs: f32, pointer: f32) -> f32 {
    if needs <= room {
        return (start + (room - needs) / 2.0).round();
    }
    // The last bit at each edge is all edge.
    let edge = (room * 0.05).max(1.0);
    let part = ((pointer - start - edge) / (room - 2.0 * edge)).clamp(0.0, 1.0);
    (start - (needs - room) * part).round()
}

/// Places a picture of this size in the room there is.
pub fn place(size: (u32, u32), room: Area, zoom: Zoom, pointer: (f32, f32)) -> Placed {
    #[allow(clippy::cast_precision_loss)]
    let (w, h) = (size.0.max(1) as f32, size.1.max(1) as f32);
    let scale = match zoom {
        Zoom::Fit => (room.width / w).min(room.height / h).max(0.01),
        Zoom::Percent(p) => f32::from(p) / 100.0,
    };
    let (width, height) = ((w * scale).round(), (h * scale).round());
    Placed {
        at: Area {
            x: along(room.x, room.width, width, pointer.0),
            y: along(room.y, room.height, height, pointer.1),
            width,
            height,
        },
        scale,
        size,
    }
}

impl Placed {
    pub fn has(&self, (x, y): (f32, f32)) -> bool {
        let a = self.at;
        x >= a.x && y >= a.y && x < a.x + a.width && y < a.y + a.height
    }

    /// The picture's pixel that is there, or the nearest one.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub fn pixel(&self, (x, y): (f32, f32)) -> (u32, u32) {
        let one = |at: f32, start: f32, scale: f32, size: u32| {
            (((at - start) / scale).max(0.0) as u32).min(size.saturating_sub(1))
        };
        (
            one(x, self.at.x, self.scale, self.size.0),
            one(y, self.at.y, self.scale, self.size.1),
        )
    }

    /// Where one of the picture's pixels is.
    #[allow(clippy::cast_precision_loss)]
    pub fn point(&self, (x, y): (i32, i32)) -> (f32, f32) {
        (
            self.at.x + x as f32 * self.scale,
            self.at.y + y as f32 * self.scale,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: Area = Area {
        x: 0.0,
        y: 40.0,
        width: 1000.0,
        height: 600.0,
    };

    #[test]
    fn a_picture_fits_and_keeps_its_shape() {
        let placed = place((1920, 1080), ROOM, Zoom::Fit, (0.0, 0.0));
        assert_eq!((placed.at.width, placed.at.height), (1000.0, 563.0));
        assert_eq!((placed.at.x, placed.at.y), (0.0, 59.0));
        assert!(!placed.has((500.0, 50.0)) && placed.has((500.0, 60.0)));
        assert_eq!(placed.pixel((0.0, 59.0)), (0, 0));
        assert_eq!(placed.pixel((999.9, 700.0)), (1919, 1079));
        assert_eq!(placed.pixel((-5.0, 0.0)), (0, 0));
    }

    #[test]
    fn a_larger_picture_follows_the_pointer_to_its_edges() {
        let zoom = Zoom::Percent(100);
        let left = place((1920, 1080), ROOM, zoom, (0.0, 40.0));
        assert_eq!((left.at.x, left.at.y), (0.0, 40.0));
        assert_eq!(left.pixel((10.0, 45.0)), (10, 5));
        let right = place((1920, 1080), ROOM, zoom, (999.0, 639.0));
        assert_eq!(right.pixel((999.0, 639.0)), (1919, 1079));
        let (x, y) = right.point((1919, 1079));
        assert_eq!((x, y), (999.0, 639.0));
    }

    #[test]
    fn zoom_goes_by_steps() {
        assert_eq!(Zoom::Fit.step(true, 0.52), Zoom::Percent(75));
        assert_eq!(Zoom::Fit.step(false, 0.52), Zoom::Percent(50));
        assert_eq!(Zoom::Fit.step(false, 0.4), Zoom::Fit);
        assert_eq!(Zoom::Percent(100).step(true, 1.0), Zoom::Percent(150));
        assert_eq!(Zoom::Percent(200).step(true, 2.0), Zoom::Percent(200));
        assert_eq!(Zoom::Percent(50).step(false, 0.5), Zoom::Percent(50));
    }
}
