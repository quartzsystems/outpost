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
//! to test with, on every system.

pub mod pattern;
#[cfg(windows)]
mod windows;

use std::{sync::Arc, time::Duration};

#[cfg(windows)]
pub use windows::{Device, Texture, displays, open, open_plain, prepare};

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

/// The displays of the desktop that has the input now.
#[cfg(not(windows))]
pub fn displays() -> Result<Vec<Display>, Error> {
    Err(Error::Failed("not on this system yet".into()))
}

/// Opens a display; 0 is the primary one.
#[cfg(not(windows))]
pub fn open(_display: u32) -> Result<Box<dyn Source>, Error> {
    Err(Error::Failed("not on this system yet".into()))
}
