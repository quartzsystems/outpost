// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What a screen shows: the displays there are, and their pictures as they
//! change.
//!
//! A [`Source`] hands over what changed since it was asked last: a picture,
//! where the cursor is, what it looks like. On Windows that is Desktop
//! Duplication, or plain GDI where there is no graphics adapter that has it;
//! [`pattern`] is a moving picture that stands in for a screen, to measure and
//! to test with, on every system. On Linux it is an X server's shared memory,
//! or what a Wayland desktop sends through PipeWire.

#[cfg(target_os = "linux")]
mod linux;
pub mod pattern;
mod still;
#[cfg(windows)]
mod windows;

use std::{sync::Arc, time::Duration};

#[cfg(target_os = "linux")]
pub use linux::{
    Board, Cast, Chosen, Lit, Seen, Spot, cannot_share, displays, has_pipewire, offers, open,
    open_plain, open_shared,
};
#[cfg(windows)]
pub use windows::{
    Board, Cover, Device, Texture, can_cover, cannot_share, displays, offers, open, open_plain,
    open_shared, prepare,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Display {
    /// Stays the same while others come and go. 0 stands for the primary one,
    /// whichever that is.
    pub id: u32,
    pub name: String,
    /// Where it is on the desktop, in pixels.
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub primary: bool,
}

/// What of this computer can be shown to somebody else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shared {
    /// A display, by its id.
    Display(u32),
    /// A window, by its handle.
    Window(isize),
    /// What this desktop lets people choose, once they are asked.
    Asked,
}

/// Something shared, until this is dropped.
pub struct Share {
    what: Shared,
    #[cfg(target_os = "linux")]
    chosen: Option<Chosen>,
}

impl Share {
    /// Waits for whoever has to choose, where the desktop asks.
    pub fn begin(what: Shared) -> Result<Self, Error> {
        Ok(Self {
            what,
            #[cfg(target_os = "linux")]
            chosen: match what {
                Shared::Asked => Some(Chosen::ask()?),
                Shared::Display(_) | Shared::Window(_) => None,
            },
        })
    }

    /// Opens it. If it changes its size, [`Error::Lost`] says that it is to be
    /// opened again.
    pub fn open(&self) -> Result<Box<dyn Source>, Error> {
        #[cfg(target_os = "linux")]
        if let Some(chosen) = &self.chosen {
            return chosen.open();
        }
        open_shared(self.what)
    }
}

/// Something to share, as people are asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub what: Shared,
    pub name: String,
}

/// Pixels in memory, row by row without gaps: blue, green, red, and a byte
/// that means nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl Bitmap {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            data: vec![0; width as usize * height as usize * 4],
        }
    }

    /// The bytes of a row.
    pub fn row(&self) -> usize {
        self.width as usize * 4
    }

    /// The same picture, `by` times smaller each way: each pixel is what those
    /// it stands for are together.
    #[must_use]
    pub fn smaller(&self, by: u32) -> Self {
        let by = by.max(1);
        let mut small = Self::new((self.width / by).max(1), (self.height / by).max(1));
        let (row, small_row) = (self.row(), small.row());
        let by = by as usize;
        // Those that are left over at the right and below are left out.
        let mut sums = vec![0u32; small_row];
        for (y, to) in small.data.chunks_exact_mut(small_row).enumerate() {
            sums.fill(0);
            let rows = self.data.chunks_exact(row).skip(y * by).take(by);
            let mut count = 0;
            for from in rows {
                count += 1;
                let pixels = from.chunks(by * 4).zip(sums.as_chunks_mut::<4>().0);
                for (pixels, sum) in pixels {
                    for pixel in pixels.as_chunks::<4>().0 {
                        for (sum, v) in sum.iter_mut().zip(pixel) {
                            *sum += u32::from(*v);
                        }
                    }
                }
            }
            let across = by.min(self.width as usize);
            let count = u32::try_from(count * across).unwrap_or(1).max(1);
            for (to, sum) in to.iter_mut().zip(&sums) {
                *to = u8::try_from(sum / count).unwrap_or(u8::MAX);
            }
        }
        small
    }
}

/// Where a picture is.
#[derive(Clone)]
pub enum Pixels {
    Memory(Arc<Bitmap>),
    #[cfg(windows)]
    Texture(Texture),
}

impl Pixels {
    /// The picture in memory, copied there unless it is already.
    pub fn to_memory(&self) -> Result<Arc<Bitmap>, Error> {
        match self {
            Self::Memory(bitmap) => Ok(bitmap.clone()),
            #[cfg(windows)]
            Self::Texture(texture) => texture.read().map(Arc::new),
        }
    }
}

#[derive(Clone)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    /// When the screen changed, in microseconds since 1970.
    pub changed_us: i64,
    pub captured_us: i64,
    pub pixels: Pixels,
}

impl Picture {
    /// The same picture in memory, so many times smaller each way.
    pub fn smaller(&self, by: u32) -> Result<Self, Error> {
        let bitmap = self.pixels.to_memory()?.smaller(by);
        Ok(Self {
            width: bitmap.width,
            height: bitmap.height,
            pixels: Pixels::Memory(Arc::new(bitmap)),
            ..*self
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor {
    /// Its hot spot, in pixels of the display.
    pub x: i32,
    pub y: i32,
    pub visible: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shape {
    pub width: u32,
    pub height: u32,
    pub hot_x: u32,
    pub hot_y: u32,
    /// Red, green, blue and opacity, not multiplied.
    pub rgba: Vec<u8>,
}

/// What is new since a source was asked last.
#[derive(Clone, Default)]
pub struct Change {
    pub picture: Option<Picture>,
    pub cursor: Option<Cursor>,
    pub shape: Option<Shape>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// The display changed its mode or its owner: open it again.
    #[error("the display changed: {0}")]
    Lost(String),
    #[error("{0}")]
    Failed(String),
}

/// One display's pictures.
pub trait Source {
    /// How it captures, for people.
    fn name(&self) -> &'static str;
    fn size(&self) -> (u32, u32);
    /// The graphics adapter its pictures are on, if they are not in memory.
    fn device(&self) -> Option<Device> {
        None
    }
    /// Waits up to `wait` for something new. The first picture comes at once.
    fn next(&mut self, wait: Duration) -> Result<Change, Error>;
}

/// There are none here yet.
#[cfg(not(windows))]
#[derive(Clone, PartialEq, Eq)]
pub enum Device {}

/// This machine's clock, in microseconds since 1970.
pub fn now_us() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_micros()).ok())
        .unwrap_or(0)
}

/// Gives each display a number that no other has and that it always gets
/// again, from what it is known by. None gets the one that stands for the
/// primary display. Those that are known by the same go by their names.
#[cfg(any(windows, target_os = "linux"))]
fn tell_apart(displays: &mut [Display], known_by: &[String]) {
    // FNV-1a.
    let number = |of: &str| {
        of.bytes().fold(0x811c_9dc5_u32, |hash, b| {
            (hash ^ u32::from(b)).wrapping_mul(0x0100_0193)
        })
    };
    for i in 0..displays.len() {
        displays[i].id = known_by.get(i).map_or(0, |known| number(known));
        while displays[i].id == 0 || displays[..i].iter().any(|d| d.id == displays[i].id) {
            displays[i].id = number(&format!("{} {}", displays[i].name, displays[i].id));
        }
    }
}

/// The displays of the desktop that has the input now.
#[cfg(not(any(windows, target_os = "linux")))]
pub fn displays() -> Result<Vec<Display>, Error> {
    Err(Error::Failed("not on this system yet".into()))
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn cannot_share() -> Option<&'static str> {
    Some("Nothing of this computer can be shown on this system yet.")
}

/// All that can be shared.
#[cfg(not(any(windows, target_os = "linux")))]
pub fn offers() -> Result<Vec<Offer>, Error> {
    Err(Error::Failed("not on this system yet".into()))
}

/// Opens something that is shared.
#[cfg(not(any(windows, target_os = "linux")))]
pub fn open_shared(_what: Shared) -> Result<Box<dyn Source>, Error> {
    Err(Error::Failed("not on this system yet".into()))
}

/// Opens a display; 0 is the primary one.
#[cfg(not(any(windows, target_os = "linux")))]
pub fn open(_display: u32) -> Result<Box<dyn Source>, Error> {
    Err(Error::Failed("not on this system yet".into()))
}

#[cfg(test)]
mod tests {
    use super::Bitmap;

    #[test]
    fn smaller_ones_are_what_the_others_were_together() {
        let mut bitmap = Bitmap::new(5, 2);
        for (i, v) in (0..).zip(&mut bitmap.data) {
            *v = i;
        }
        let small = bitmap.smaller(2);
        assert_eq!((small.width, small.height), (2, 1));
        assert_eq!(small.data, [12, 13, 14, 15, 20, 21, 22, 23]);
        assert_eq!(bitmap.smaller(1), bitmap);
        assert_eq!(bitmap.smaller(9).data.len(), 4);
    }
}
