// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What a helper works with.

use capture::{Device, Display, Error, Source, pattern::Pattern};
use input::{Input, Recorder};
use video::{Encoder, Plain, Settings};

/// The device's screen, encoders and input. What it makes stays on the thread
/// it is made on.
pub trait Kit: Send + Sync {
    fn displays(&self) -> Result<Vec<Display>, Error>;
    /// Opens a display by its id.
    fn open(&self, display: u32) -> Result<Box<dyn Source>, Error>;
    /// The best encoder there is for pictures on this adapter, or in memory,
    /// except those that failed before, by their names.
    fn encoder(
        &self,
        settings: Settings,
        device: Option<&Device>,
        software: bool,
        failed: &[String],
    ) -> Result<Box<dyn Encoder>, video::Error>;
    fn input(&self) -> Box<dyn Input + Send>;
}

/// A device without a screen: a moving picture that is not encoded, and input
/// that is written down.
#[derive(Clone)]
pub struct Pretend {
    pub width: u32,
    pub height: u32,
    pub input: Recorder,
}

impl Kit for Pretend {
    fn displays(&self) -> Result<Vec<Display>, Error> {
        Ok(vec![Pattern::new(self.width, self.height).display()])
    }

    fn open(&self, _display: u32) -> Result<Box<dyn Source>, Error> {
        Ok(Box::new(Pattern::new(self.width, self.height)))
    }

    fn encoder(
        &self,
        settings: Settings,
        _device: Option<&Device>,
        _software: bool,
        _failed: &[String],
    ) -> Result<Box<dyn Encoder>, video::Error> {
        Ok(Box::new(Plain::new(settings.width, settings.height)))
    }

    fn input(&self) -> Box<dyn Input + Send> {
        Box::new(self.input.clone())
    }
}
