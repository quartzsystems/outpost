// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Screenshots: a display's next whole picture, every pixel of it.

use std::{
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

use capture::Picture;
use session::blob::Blob;
use wire::remote::{Notice, ScreenshotWanted, blob_part::Kind};

use crate::{outgoing::Outgoing, show::Order};

/// A display that shows nothing for so long has nothing to be taken.
const PATIENCE: Duration = Duration::from_secs(5);
/// So many at a time are enough for anybody.
const MOST: usize = 16;

/// What a display's thread is told.
pub enum Tell {
    /// Begin with a key frame.
    KeyFrame,
    /// Take the screenshot of this number.
    Shot(u32),
}

/// Those that are yet to be taken.
#[derive(Default)]
pub struct Shots(Vec<(ScreenshotWanted, Instant)>);

impl Shots {
    pub fn add(&mut self, wanted: ScreenshotWanted) {
        if self.0.len() < MOST {
            self.0.push((wanted, Instant::now()));
        }
    }

    /// The numbers of this display's.
    pub fn of(&self, display: u32) -> impl Iterator<Item = u32> {
        let of = self.0.iter().filter(move |(w, _)| w.display == display);
        of.map(|(w, _)| w.number)
    }

    pub fn taken(&mut self, number: u32) {
        self.0.retain(|(w, _)| w.number != number);
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// Says so of those that nothing came of.
    pub fn look(&mut self, out: &Outgoing) {
        let late = self.0.extract_if(.., |(_, at)| at.elapsed() > PATIENCE);
        if late.count() > 0 {
            failed(out, "the display shows nothing now");
        }
    }
}

fn failed(out: &Outgoing, why: &str) {
    out.now(Notice {
        text: format!("The screenshot was not taken: {why}."),
    });
}

/// Sends this picture. Packing takes a while, for which the display's other
/// pictures do not wait.
pub fn take(out: &Arc<Outgoing>, again: &mpsc::Sender<Order>, picture: &Picture, number: u32) {
    let bitmap = picture.pixels.to_memory();
    let (out, again) = (out.clone(), again.clone());
    thread::spawn(move || {
        match bitmap.and_then(|b| b.to_png()) {
            Ok(png) => out.behind(Blob {
                kind: Kind::Screenshot,
                number,
                data: png.into(),
                ..Blob::default()
            }),
            Err(e) => failed(&out, &e.to_string()),
        }
        let _ = again.send(Order::Taken(number));
    });
}
