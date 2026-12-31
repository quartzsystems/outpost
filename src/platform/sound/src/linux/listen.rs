// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Listening to all that the default output plays: its monitor.

use std::{ffi::CString, sync::mpsc, time::Duration};

use pollster::block_on;
use pulseaudio::protocol::{
    RecordStreamParams,
    stream::{BufferAttr, StreamFlags},
};

use super::{bytes, channels, failed, output, server, spec};
use crate::{Error, Source, bits::Bits, now_us};

/// It says what it has in parts so large.
const PART: Duration = Duration::from_millis(10);

/// Whether there is an output to listen to.
pub fn can_listen() -> Result<(), Error> {
    output(&server()?).map(drop)
}

/// Listens to the default output.
pub fn listen() -> Result<Box<dyn Source>, Error> {
    let server = server()?;
    let name = output(&server)?;
    let monitor = CString::new([&name[..], b".monitor"].concat())
        .map_err(|_| Error("the sound output has no name".into()))?;
    let (say, parts) = mpsc::channel();
    let hear = move |data: &[u8]| {
        let samples = data.as_chunks::<2>().0.iter();
        let samples: Vec<i16> = samples.map(|s| i16::from_le_bytes(*s)).collect();
        // Nobody listens any more: the stream is about to end.
        let _ = say.send((now_us(), samples));
    };
    let params = RecordStreamParams {
        sample_spec: spec(),
        channel_map: channels(),
        source_name: Some(monitor),
        buffer_attr: BufferAttr {
            max_length: u32::MAX,
            fragment_size: bytes(PART),
            ..BufferAttr::default()
        },
        flags: StreamFlags {
            adjust_latency: true,
            // Another output is noticed below, with its monitor.
            no_move: true,
            ..StreamFlags::default()
        },
        ..RecordStreamParams::default()
    };
    let stream = block_on(server.create_record_stream(params, hear))
        .map_err(failed("listening to the sound output"))?;
    Ok(Bits::source(parts, move || {
        // The stream is there for as long as this is.
        let _ = &stream;
        if output(&server)? != name {
            return Err(Error("another sound output is used now".into()));
        }
        Ok(())
    }))
}
