// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Where the picture is in the window, and where the pointer is in the
//! picture. All in the window's pixels.

use wire::remote::Display;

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

impl Area {
    pub fn has(&self, (x, y): (f32, f32)) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.width && y < self.y + self.height
    }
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

/// Some of a device's displays, as Windows arranges them there. The picture of
/// them all is as large as what is around them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Desk {
    left: i32,
    top: i32,
    pub size: (u32, u32),
    pub displays: Vec<Display>,
}

impl Desk {
    pub fn of(displays: Vec<Display>) -> Self {
        let end = |start: i32, size: u32| start.saturating_add_unsigned(size);
        let left = displays.iter().map(|d| d.x).min().unwrap_or(0);
        let top = displays.iter().map(|d| d.y).min().unwrap_or(0);
        let right = displays.iter().map(|d| end(d.x, d.width)).max();
        let bottom = displays.iter().map(|d| end(d.y, d.height)).max();
        Self {
            left,
            top,
            size: (
                right.unwrap_or(0).abs_diff(left),
                bottom.unwrap_or(0).abs_diff(top),
            ),
            displays,
        }
    }

    /// Where one of them is. Its edges are where those of its neighbors are.
    pub fn area(&self, display: &Display, placed: &Placed) -> Area {
        let from = (display.x - self.left, display.y - self.top);
        let to = (
            from.0.saturating_add_unsigned(display.width),
            from.1.saturating_add_unsigned(display.height),
        );
        let ((x, y), (right, bottom)) = (placed.point(from), placed.point(to));
        let (x, y) = (x.round(), y.round());
        Area {
            x,
            y,
            width: right.round() - x,
            height: bottom.round() - y,
        }
    }

    /// The display the pointer is on, or else the nearest one, and the pixel
    /// of it there.
    pub fn pixel(&self, placed: &Placed, pointer: (f32, f32)) -> Option<(u32, u32, u32)> {
        let (x, y) = placed.pixel(pointer);
        let (x, y) = (
            self.left.saturating_add_unsigned(x),
            self.top.saturating_add_unsigned(y),
        );
        let near = |at: i32, start: i32, size: u32| {
            let last = start.saturating_add_unsigned(size.saturating_sub(1));
            let at_most = at.clamp(start, last.max(start));
            (at_most.abs_diff(start), u64::from(at.abs_diff(at_most)))
        };
        self.displays
            .iter()
            .map(|d| {
                let ((x, across), (y, down)) = (near(x, d.x, d.width), near(y, d.y, d.height));
                (across.pow(2).saturating_add(down.pow(2)), (d.id, x, y))
            })
            .min_by_key(|(far, _)| *far)
            .map(|(_, found)| found)
    }

    /// Whether the pointer is on one of them.
    pub fn has(&self, placed: &Placed, pointer: (f32, f32)) -> bool {
        self.displays
            .iter()
            .any(|d| self.area(d, placed).has(pointer))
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
        assert!(!placed.at.has((500.0, 50.0)) && placed.at.has((500.0, 60.0)));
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

    fn display(id: u32, x: i32, y: i32, width: u32, height: u32) -> Display {
        Display {
            id,
            x,
            y,
            width,
            height,
            ..Display::default()
        }
    }

    #[test]
    fn displays_are_where_the_device_has_them() {
        // One to the left of the primary one and lower, and one above it.
        let desk = Desk::of(vec![
            display(1, 0, 0, 1000, 800),
            display(2, -500, 400, 500, 400),
            display(3, 0, -600, 1000, 600),
        ]);
        assert_eq!(desk.size, (1500, 1400));
        let room = Area {
            width: 750.0,
            height: 700.0,
            ..Area::default()
        };
        let placed = place(desk.size, room, Zoom::Fit, (0.0, 0.0));
        let at = |i: usize| {
            let a = desk.area(&desk.displays[i], &placed);
            (a.x, a.y, a.width, a.height)
        };
        assert_eq!(at(0), (250.0, 300.0, 500.0, 400.0));
        assert_eq!(at(1), (0.0, 500.0, 250.0, 200.0));
        assert_eq!(at(2), (250.0, 0.0, 500.0, 300.0));
        // Across the edge from one to the next.
        assert_eq!(desk.pixel(&placed, (249.0, 600.0)), Some((2, 498, 200)));
        assert_eq!(desk.pixel(&placed, (250.0, 600.0)), Some((1, 0, 600)));
        assert_eq!(desk.pixel(&placed, (260.0, 299.0)), Some((3, 20, 598)));
        assert!(desk.has(&placed, (10.0, 510.0)));
        // Where there is none, the nearest.
        assert!(!desk.has(&placed, (100.0, 450.0)));
        assert_eq!(desk.pixel(&placed, (100.0, 450.0)), Some((2, 200, 0)));
        assert_eq!(Desk::of(Vec::new()).pixel(&placed, (0.0, 0.0)), None);
    }

    #[test]
    fn neighbors_touch_at_every_scale() {
        let desk = Desk::of(vec![
            display(1, 0, 0, 1920, 1080),
            display(2, 1920, 0, 2560, 1440),
        ]);
        for width in 300..900u16 {
            let room = Area {
                width: f32::from(width),
                height: 700.0,
                ..Area::default()
            };
            let placed = place(desk.size, room, Zoom::Fit, (0.0, 0.0));
            let (a, b) = (
                desk.area(&desk.displays[0], &placed),
                desk.area(&desk.displays[1], &placed),
            );
            assert!((a.x + a.width - b.x).abs() < 0.01, "{width}: {a:?} {b:?}");
        }
    }
}
