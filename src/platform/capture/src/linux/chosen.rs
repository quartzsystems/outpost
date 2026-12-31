// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A monitor or a window of a Wayland desktop, which asks itself what is to be
//! shown to others.

use std::{sync::Arc, time::Duration};

use portal::{Refusal, Shown};

use super::cast::{Cast, Seen};
use crate::{Bitmap, Change, Error, Pixels, Source};

/// Somebody looks for the right window.
const CHOSEN_WITHIN: Duration = Duration::from_secs(180);

/// What was chosen, for as long as this is there.
pub struct Chosen {
    shown: Shown,
    cast: Cast,
}

impl Chosen {
    /// Asks, and waits until something was chosen.
    pub fn ask() -> Result<Self, Error> {
        let failed = |e: String| Error::Failed(e);
        let shown = Shown::ask(CHOSEN_WITHIN).map_err(|e| match e {
            Refusal::No | Refusal::Nobody => failed("nothing was chosen".into()),
            Refusal::Impossible(why) => failed(why),
        })?;
        let screens: Vec<Seen> = shown.screens.iter().map(seen).collect();
        let pictures = shown.pictures().map_err(|e| failed(e.to_string()))?;
        Ok(Self {
            cast: Cast::new(pictures, &screens)?,
            shown,
        })
    }

    pub fn open(&self) -> Result<Box<dyn Source>, Error> {
        if self.shown.is_closed() {
            return Err(Error::Failed("this desktop has ended it".into()));
        }
        self.cast.open(0).map(|source| Box::new(Even(source)) as _)
    }
}

fn seen(screen: &portal::Screen) -> Seen {
    Seen {
        node: screen.node,
        x: screen.x,
        y: screen.y,
        width: screen.width,
        height: screen.height,
    }
}

/// Encoders want even sides, and windows have any.
struct Even(Box<dyn Source>);

fn even(size: (u32, u32)) -> (u32, u32) {
    ((size.0 & !1).max(2), (size.1 & !1).max(2))
}

/// Without what is too much at the right and below, or with black there.
fn cut(bitmap: &Bitmap, (width, height): (u32, u32)) -> Bitmap {
    let mut cut = Bitmap::new(width, height);
    let row = bitmap.row().min(cut.row());
    let to_row = cut.row();
    let to = cut.data.chunks_exact_mut(to_row);
    for (from, to) in bitmap.data.chunks_exact(bitmap.row().max(1)).zip(to) {
        to[..row].copy_from_slice(&from[..row]);
    }
    cut
}

impl Source for Even {
    fn name(&self) -> &'static str {
        self.0.name()
    }

    fn size(&self) -> (u32, u32) {
        even(self.0.size())
    }

    fn next(&mut self, wait: Duration) -> Result<Change, Error> {
        let mut change = self.0.next(wait)?;
        let (width, height) = self.size();
        if let Some(picture) = &mut change.picture
            && (picture.width, picture.height) != (width, height)
        {
            let whole = picture.pixels.to_memory()?;
            picture.pixels = Pixels::Memory(Arc::new(cut(&whole, (width, height))));
            (picture.width, picture.height) = (width, height);
        }
        Ok(change)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_with_odd_sides_loses_what_is_too_much() {
        let mut bitmap = Bitmap::new(3, 3);
        for (i, v) in (0..).zip(&mut bitmap.data) {
            *v = i;
        }
        assert_eq!(even((3, 3)), (2, 2));
        assert_eq!(even((1, 5)), (2, 4));
        let cut = cut(&bitmap, (2, 2));
        assert_eq!(cut.data[..8], bitmap.data[..8]);
        assert_eq!(cut.data[8..], bitmap.data[12..20]);
    }
}
