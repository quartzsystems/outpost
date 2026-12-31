// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A Mac's sound: what it plays through ScreenCaptureKit, playing through an
//! audio queue, which follows the default output by itself.

#![allow(unsafe_code)]

mod play;

use std::sync::mpsc;

use capture::Sound;

pub use self::play::Player;
use crate::{Error, Source, bits::Bits, now_us};

fn failed(e: capture::Error) -> Error {
    Error(e.to_string())
}

/// Whether what is played may be heard.
pub fn can_listen() -> Result<(), Error> {
    if !capture::may_see() {
        return Err(Error("Screen Recording is not allowed on this Mac".into()));
    }
    capture::displays().map(drop).map_err(failed)
}

/// Listens to all that this Mac plays, whatever it plays it on.
pub fn listen() -> Result<Box<dyn Source>, Error> {
    let (say, bits) = mpsc::channel();
    let sound = Sound::listen(move |samples| {
        // Nobody listens any more: it is about to end.
        let _ = say.send((now_us(), samples.to_vec()));
    });
    let sound = sound.map_err(failed)?;
    Ok(Bits::source(bits, move || sound.check().map_err(failed)))
}
