// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What a helper works with.

use std::{
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use capture::{Change, Device, Display, Error, Source, pattern::Pattern};
use input::{Input, Recorder};
use video::{Encoder, Plain, Settings};

/// The device's screen, encoders and input. What it makes stays on the thread
/// it is made on.
pub trait Kit: Send + Sync {
    /// Asked for often: a display that is gone or changed is noticed by this.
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

/// The displays of a device without any, to be changed at will.
#[derive(Clone, Default)]
pub struct Desk(Arc<Mutex<Vec<Display>>>);

impl Desk {
    /// Displays of these sizes beside each other, the first one the primary.
    pub fn of(sizes: &[(u32, u32)]) -> Self {
        let mut x = 0;
        let displays = (1..).zip(sizes).map(|(id, &(width, height))| {
            let display = Display {
                id,
                name: format!("Pretend {id}"),
                x,
                y: 0,
                width,
                height,
                primary: id == 1,
            };
            x += width.cast_signed();
            display
        });
        Self(Arc::new(Mutex::new(displays.collect())))
    }

    pub fn displays(&self) -> MutexGuard<'_, Vec<Display>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn find(&self, id: u32) -> Result<Display, Error> {
        let found = self.displays().iter().find(|d| d.id == id).cloned();
        found.ok_or_else(|| Error::Lost("there is no such display".into()))
    }
}

/// A device without a screen: a moving picture on each display that is not
/// encoded, and input that is written down.
#[derive(Clone)]
pub struct Pretend {
    pub desk: Desk,
    pub input: Recorder,
}

impl Kit for Pretend {
    fn displays(&self) -> Result<Vec<Display>, Error> {
        Ok(self.desk.displays().clone())
    }

    fn open(&self, display: u32) -> Result<Box<dyn Source>, Error> {
        let display = self.desk.find(display)?;
        Ok(Box::new(Moving {
            pattern: Pattern::new(display.width, display.height),
            desk: self.desk.clone(),
            display,
        }))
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

/// The pattern on one of the desk's displays, for as long as that is as it was.
struct Moving {
    pattern: Pattern,
    desk: Desk,
    display: Display,
}

impl Source for Moving {
    fn name(&self) -> &'static str {
        self.pattern.name()
    }

    fn size(&self) -> (u32, u32) {
        self.pattern.size()
    }

    fn next(&mut self, wait: Duration) -> Result<Change, Error> {
        if self.desk.find(self.display.id)? != self.display {
            return Err(Error::Lost("it is another one now".into()));
        }
        self.pattern.next(wait)
    }
}
