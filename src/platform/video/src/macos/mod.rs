// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! H.264 through VideoToolbox, which is macOS's own way to the Mac's encoders
//! and decoders.

#![allow(unsafe_code)]

mod decode;
mod encode;

use objc2_core_foundation::{CFDictionary, CFRetained, CFString, CFType};
use objc2_core_media::{CMTime, CMTimeFlags};

pub use self::{
    decode::decoder,
    encode::{encoder, encoders},
};
use crate::Error;

/// The dictionary of these, as the system takes it.
fn dictionary(all: &[(&CFString, &CFType)]) -> CFRetained<CFDictionary<CFString, CFType>> {
    let (keys, values): (Vec<_>, Vec<_>) = all.iter().copied().unzip();
    CFDictionary::from_slices(&keys, &values)
}

fn check(status: i32, what: &str) -> Result<(), Error> {
    if status == 0 {
        Ok(())
    } else {
        Err(Error(format!("{what}: VideoToolbox says {status}")))
    }
}

fn time(value: i64, per_second: i32) -> CMTime {
    CMTime {
        value,
        timescale: per_second,
        flags: CMTimeFlags::Valid,
        epoch: 0,
    }
}
