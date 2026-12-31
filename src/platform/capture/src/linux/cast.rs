// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The screens that somebody at a Wayland desktop allowed to be seen, as its
//! portal hands them over.

use std::{
    os::fd::OwnedFd,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use super::pipewire::{self, Look, Stream};
use crate::{
    Bitmap, Change, Cursor, Display, Error, Picture, Pixels, Shape, Source, now_us, tell_apart,
};

/// The desktop says how large its pictures are within this time.
const SIZES_WITHIN: Duration = Duration::from_secs(5);
/// One that begins to send again does so with a whole picture, unless it has
/// nothing new; then the last one still is what it shows.
const FRESH_WITHIN: Duration = Duration::from_millis(500);

/// A screen, as the portal describes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    /// PipeWire's number.
    pub node: u32,
    /// In the desktop's own units, which may be several pixels.
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Where a pixel of the desktop is for the portal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spot {
    /// PipeWire's number of the screen.
    pub node: u32,
    /// Within that screen, in the desktop's own units.
    pub x: f64,
    pub y: f64,
}

struct One {
    seen: Seen,
    stream: Stream,
    id: u32,
    name: String,
    /// Pixels to a unit.
    scale: f64,
    /// The picture that was there last, for whoever looks next.
    last: Mutex<Option<Arc<Bitmap>>>,
}

/// Is there for as long as they may be seen.
#[derive(Clone)]
pub struct Cast(Arc<Vec<One>>);

fn scale(seen: &Seen, pixels: (u32, u32)) -> f64 {
    let scale = f64::from(pixels.0) / f64::from(seen.width.max(1));
    if seen.width > 0 && (0.25..=8.0).contains(&scale) {
        scale
    } else {
        1.0
    }
}

/// Where they are in pixels: with the largest scale none covers another.
fn places(screens: &[(Seen, f64)]) -> Vec<(i32, i32)> {
    let most = screens.iter().map(|s| s.1).fold(0.0, f64::max);
    #[allow(clippy::cast_possible_truncation)]
    let far = |v: i32| (f64::from(v) * most).round() as i32;
    // The primary one begins at zero.
    let first = screens.first().map_or((0, 0), |s| (s.0.x, s.0.y));
    let place = |s: &(Seen, f64)| (far(s.0.x - first.0), far(s.0.y - first.1));
    screens.iter().map(place).collect()
}

impl Cast {
    /// `fd` leads to a PipeWire with just these screens in it.
    pub fn new(fd: OwnedFd, screens: &[Seen]) -> Result<Self, Error> {
        // The one that has the desktop's beginning is taken for the primary one:
        // nobody says.
        let mut screens = screens.to_vec();
        screens.sort_by_key(|s| ((s.x, s.y) != (0, 0), s.x, s.y));
        let nodes: Vec<u32> = screens.iter().map(|s| s.node).collect();
        let streams = pipewire::connect(fd, &nodes)?;
        let until = Instant::now() + SIZES_WITHIN;
        let mut all = Vec::new();
        for (number, (seen, stream)) in (1..).zip(screens.into_iter().zip(streams)) {
            let left = until.saturating_duration_since(Instant::now());
            let size = stream.news(left, |n| match (&n.broken, n.size) {
                (Some(why), _) => Some(Err(Error::Failed(why.clone()))),
                (None, size) => size.map(Ok),
            });
            let size =
                size.unwrap_or_else(|| Err(Error::Failed("the desktop sends no pictures".into())))?;
            stream.runs(false);
            all.push(One {
                scale: scale(&seen, size),
                seen,
                stream,
                id: 0,
                name: format!("Monitor {number}"),
                last: Mutex::default(),
            });
        }
        let this = Self(Arc::new(all));
        // By their place: PipeWire's numbers are others each time.
        let mut displays = this.displays()?;
        let known: Vec<String> = this
            .0
            .iter()
            .map(|o| format!("screen at {} {}", o.seen.x, o.seen.y))
            .collect();
        tell_apart(&mut displays, &known);
        let mut all = Arc::into_inner(this.0).unwrap_or_default();
        for (one, display) in all.iter_mut().zip(displays) {
            one.id = display.id;
        }
        Ok(Self(Arc::new(all)))
    }

    /// Those there are. Fails once the desktop has ended any of them.
    pub fn displays(&self) -> Result<Vec<Display>, Error> {
        let scales: Vec<_> = self.0.iter().map(|o| (o.seen, o.scale)).collect();
        let each = self.0.iter().zip(places(&scales)).enumerate();
        each.map(|(i, (one, (x, y)))| {
            let (width, height) = one.size()?;
            Ok(Display {
                id: one.id,
                name: one.name.clone(),
                x,
                y,
                width,
                height,
                primary: i == 0,
            })
        })
        .collect()
    }

    /// Opens one by its id; 0 is the primary one.
    pub fn open(&self, display: u32) -> Result<Box<dyn Source>, Error> {
        let found = self.0.iter().position(|o| o.id == display || display == 0);
        let of = found.ok_or_else(|| Error::Lost("there is no such display".into()))?;
        let one = &self.0[of];
        let size = one.size()?;
        // What is still there is from before.
        one.stream.news(Duration::ZERO, |n| {
            n.picture = None;
            Some(())
        });
        one.stream.runs(true);
        Ok(Box::new(Watched {
            cast: self.clone(),
            of,
            size,
            began: Some(Instant::now()),
        }))
    }

    /// Where on which screen this pixel is, or the nearest there is.
    pub fn spot(&self, x: i32, y: i32) -> Option<Spot> {
        let displays = self.displays().ok()?;
        let near = |v: i32, from: i32, size: u32| {
            let most = size.max(1).cast_signed().saturating_sub(1);
            v.saturating_sub(from).clamp(0, most)
        };
        let within = displays.iter().zip(self.0.iter()).map(|(d, one)| {
            let (dx, dy) = (near(x, d.x, d.width), near(y, d.y, d.height));
            let off = |v: i32, from: i32, within: i32| i64::from(v) - i64::from(from + within);
            let far = off(x, d.x, dx).abs() + off(y, d.y, dy).abs();
            let spot = Spot {
                node: one.seen.node,
                x: f64::from(dx) / one.scale,
                y: f64::from(dy) / one.scale,
            };
            (far, spot)
        });
        within.min_by_key(|(far, _)| *far).map(|(_, spot)| spot)
    }
}

impl One {
    fn size(&self) -> Result<(u32, u32), Error> {
        self.stream
            .news(Duration::ZERO, |n| match (&n.broken, n.size) {
                (Some(why), _) => Some(Err(Error::Lost(why.clone()))),
                (None, size) => size.map(Ok),
            })
            .unwrap_or_else(|| Err(Error::Lost("it has no size now".into())))
    }

    fn last(&self) -> std::sync::MutexGuard<'_, Option<Arc<Bitmap>>> {
        self.last.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One that somebody looks at.
struct Watched {
    cast: Cast,
    of: usize,
    size: (u32, u32),
    /// Until the first picture has come.
    began: Option<Instant>,
}

/// Colors that are not multiplied with their opacity any more.
fn apart(mut look: Look) -> Shape {
    for pixel in look.rgba.as_chunks_mut::<4>().0 {
        let [colors @ .., opacity] = pixel;
        let opacity = u32::from(*opacity);
        for v in colors {
            let whole = (u32::from(*v) * 255 + opacity / 2).checked_div(opacity);
            *v = u8::try_from(whole.unwrap_or(0)).unwrap_or(u8::MAX);
        }
    }
    let within = |v: i32, side: u32| u32::try_from(v).unwrap_or(0).min(side - 1);
    Shape {
        hot_x: within(look.hot.0, look.width),
        hot_y: within(look.hot.1, look.height),
        width: look.width,
        height: look.height,
        rgba: look.rgba,
    }
}

impl Source for Watched {
    fn name(&self) -> &'static str {
        "PipeWire"
    }

    fn size(&self) -> (u32, u32) {
        self.size
    }

    fn next(&mut self, wait: Duration) -> Result<Change, Error> {
        let one = &self.cast.0[self.of];
        let size = self.size;
        let came = one.stream.news(wait, |n| {
            if let Some(why) = &n.broken {
                return Some(Err(Error::Lost(why.clone())));
            }
            if n.size != Some(size) {
                return Some(Err(Error::Lost("it has another size".into())));
            }
            let new = (n.picture.take(), n.pointer.take(), n.look.take());
            (new.0.is_some() || new.1.is_some() || new.2.is_some()).then_some(Ok(new))
        });
        let (picture, pointer, look) = came.transpose()?.unwrap_or_default();
        let mut change = Change::default();
        if let Some((bitmap, at)) = picture {
            // Whoever has the one before may be done with it, and then its
            // memory is used again.
            if let Some(before) = one.last().replace(bitmap.clone()) {
                one.stream.gives_back(before);
            }
            self.began = None;
            change.picture = Some(picture_of(bitmap, at));
        } else if self.began.is_some_and(|b| b.elapsed() >= FRESH_WITHIN) {
            self.began = None;
            let last = one.last().clone();
            let last = last.filter(|b| (b.width, b.height) == size);
            change.picture = last.map(|b| picture_of(b, now_us()));
        }
        if let Some(look) = look {
            change.shape = Some(apart(look));
        }
        if let Some(now) = pointer {
            change.cursor = Some(Cursor {
                x: now.x,
                y: now.y,
                visible: now.visible,
            });
        }
        Ok(change)
    }
}

fn picture_of(bitmap: Arc<Bitmap>, changed_us: i64) -> Picture {
    Picture {
        width: bitmap.width,
        height: bitmap.height,
        changed_us,
        captured_us: now_us(),
        pixels: Pixels::Memory(bitmap),
    }
}

impl Drop for Watched {
    fn drop(&mut self) {
        self.cast.0[self.of].stream.runs(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(x: i32, y: i32, width: i32, height: i32) -> Seen {
        Seen {
            node: 1,
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn no_screen_covers_another_whatever_their_scales() {
        let (left, right) = (seen(0, 0, 1920, 1080), seen(1920, 100, 1280, 720));
        let scales = (scale(&left, (3840, 2160)), scale(&right, (1280, 720)));
        assert_eq!(scales, (2.0, 1.0));
        let places = places(&[(left, scales.0), (right, scales.1)]);
        assert_eq!(places, [(0, 0), (3840, 200)]);
        // Where the portal does not say how large it is.
        let scale = scale(&seen(0, 0, 0, 0), (1280, 720));
        assert!((scale - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn a_cursor_has_its_colors_whole() {
        let shape = apart(Look {
            width: 2,
            height: 1,
            hot: (-1, 9),
            rgba: vec![64, 128, 0, 128, 9, 9, 9, 0],
        });
        assert_eq!((shape.hot_x, shape.hot_y), (0, 0));
        assert_eq!(shape.rgba, [128, 255, 0, 128, 0, 0, 0, 0]);
    }
}
