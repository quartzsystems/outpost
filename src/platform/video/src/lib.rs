// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Pictures made small, and pictures again.
//!
//! H.264 through the system's own codecs: on Windows Media Foundation, with
//! the graphics adapter's encoders and decoders first and Microsoft's own
//! after them; on Linux VA-API, which is the graphics adapter's; on macOS
//! VideoToolbox. Where there is none, Outpost's own takes its place ([`tiles`]),
//! which needs nothing of the system. Where the system reads no H.264, the feature
//! `openh264` does, which is for the viewer. [`Plain`] leaves pictures as they are,
//! for tests on every system.

mod color;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(feature = "openh264")]
mod software;
pub mod tiles;
#[cfg(any(target_os = "linux", target_os = "macos", feature = "openh264", test))]
mod units;
#[cfg(windows)]
mod windows;

use std::sync::Arc;

use capture::{Bitmap, Device, Picture, Pixels};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    H264,
    /// Outpost's own.
    Tiles,
    Plain,
}

/// What to encode for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub width: u32,
    pub height: u32,
    pub bits_per_second: u32,
    pub frames_per_second: u32,
}

/// An encoded picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    pub data: Vec<u8>,
    /// It can be decoded without any before it.
    pub key: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Error(pub String);

/// One picture in, one out: nothing is held back to make others smaller.
pub trait Encoder {
    fn codec(&self) -> Codec;
    /// For people.
    fn name(&self) -> String;
    fn hardware(&self) -> bool;
    /// From the next picture on.
    fn set_rate(&mut self, bits_per_second: u32, frames_per_second: u32);
    fn encode(&mut self, picture: &Picture, key: bool) -> Result<Packet, Error>;
    /// Whether the same picture once more would be sharper; `None` if it does
    /// not know.
    fn unfinished(&self) -> Option<bool> {
        None
    }
}

pub trait Decoder {
    fn name(&self) -> String;
    fn hardware(&self) -> bool;
    /// The picture, if this was enough for one.
    fn decode(&mut self, data: &[u8]) -> Result<Option<Pixels>, Error>;
}

/// Neither makes anything smaller nor loses anything.
pub struct Plain {
    width: u32,
    height: u32,
}

impl Plain {
    pub fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }
}

impl Encoder for Plain {
    fn codec(&self) -> Codec {
        Codec::Plain
    }

    fn name(&self) -> String {
        "None".into()
    }

    fn hardware(&self) -> bool {
        false
    }

    fn set_rate(&mut self, _: u32, _: u32) {}

    fn encode(&mut self, picture: &Picture, _key: bool) -> Result<Packet, Error> {
        let bitmap = picture
            .pixels
            .to_memory()
            .map_err(|e| Error(e.to_string()))?;
        Ok(Packet {
            data: bitmap.data.clone(),
            key: true,
        })
    }
}

impl Decoder for Plain {
    fn name(&self) -> String {
        "None".into()
    }

    fn hardware(&self) -> bool {
        false
    }

    fn decode(&mut self, data: &[u8]) -> Result<Option<Pixels>, Error> {
        if data.len() != self.width as usize * self.height as usize * 4 {
            return Err(Error("a picture of another size".into()));
        }
        Ok(Some(Pixels::Memory(Arc::new(Bitmap {
            width: self.width,
            height: self.height,
            data: data.to_vec(),
        }))))
    }
}

/// The names of all encoders of H.264 this system has, and whether each is
/// hardware.
pub fn encoders() -> Vec<(String, bool)> {
    #[cfg(windows)]
    return windows::encoders();
    #[cfg(target_os = "linux")]
    return linux::encoders();
    #[cfg(target_os = "macos")]
    return macos::encoders();
}

/// The best encoder of H.264 there is, except those that failed. `device` is
/// the adapter that has the pictures, if it is not memory that does.
pub fn encoder(
    settings: Settings,
    device: Option<&Device>,
    software: bool,
    failed: &[String],
) -> Result<Box<dyn Encoder>, Error> {
    #[cfg(windows)]
    return windows::encoder(settings, device, software, failed);
    #[cfg(target_os = "linux")]
    return linux::encoder(settings, device, software, failed);
    #[cfg(target_os = "macos")]
    return macos::encoder(settings, device, software, failed);
}

/// A decoder for pictures of this size, which it leaves on `device` if there
/// is one and that can decode. `software`: not with a graphics adapter.
pub fn decoder(
    codec: Codec,
    width: u32,
    height: u32,
    device: Option<&Device>,
    software: bool,
) -> Result<Box<dyn Decoder>, Error> {
    match codec {
        Codec::Plain => Ok(Box::new(Plain::new(width, height))),
        Codec::Tiles => Ok(Box::new(tiles::TileDecoder::new(width, height)?)),
        #[cfg(windows)]
        Codec::H264 => windows::decoder(width, height, device.filter(|_| !software)),
        #[cfg(target_os = "macos")]
        Codec::H264 => {
            // The system chooses by itself.
            let _ = (device, software);
            macos::decoder(width, height)
        }
        #[cfg(target_os = "linux")]
        Codec::H264 => {
            let _ = device;
            if !software && let Ok(decoder) = linux::decoder(width, height) {
                return Ok(decoder);
            }
            #[cfg(feature = "openh264")]
            return Ok(Box::new(software::Software::new(width, height)?));
            #[cfg(not(feature = "openh264"))]
            Err(Error("not on this system yet".into()))
        }
    }
}
