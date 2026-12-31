// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Listening to all that the default output plays: its monitor.

use std::{
    ffi::CString,
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

use pollster::block_on;
use pulseaudio::{
    Client, RecordStream,
    protocol::{
        RecordStreamParams,
        stream::{BufferAttr, StreamFlags},
    },
};

use super::{CHECK_EVERY, bytes, channels, failed, output, server, spec};
use crate::{Error, PIECE, PIECE_TIME, Piece, Source, now_us};

/// It says what it has in parts so large.
const PART: Duration = Duration::from_millis(10);
/// After so long without anything new, a piece is not waited for to be whole.
const ENDS_AFTER: Duration = Duration::from_millis(40);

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
    Ok(Box::new(Monitor {
        parts,
        server,
        name,
        checked: Instant::now(),
        came: Instant::now(),
        begins_us: 0,
        samples: Vec::new(),
        _stream: stream,
    }))
}

struct Monitor {
    parts: Receiver<(i64, Vec<i16>)>,
    server: Client,
    /// Which output it is.
    name: Vec<u8>,
    checked: Instant,
    /// When there was last something.
    came: Instant,
    /// When the first of these was played.
    begins_us: i64,
    samples: Vec<i16>,
    _stream: RecordStream,
}

/// So many samples last for so long.
fn lasts_us(samples: usize) -> i64 {
    let piece = i64::try_from(PIECE_TIME.as_micros()).unwrap_or(0);
    i64::try_from(samples).unwrap_or(0) * piece / PIECE as i64
}

impl Source for Monitor {
    fn next(&mut self, wait: Duration) -> Result<Option<Piece>, Error> {
        let until = Instant::now() + wait;
        loop {
            if self.checked.elapsed() > CHECK_EVERY {
                self.checked = Instant::now();
                if output(&self.server)? != self.name {
                    return Err(Error("another sound output is used now".into()));
                }
            }
            if !self.samples.is_empty() && self.came.elapsed() > ENDS_AFTER {
                let whole = self.samples.len().next_multiple_of(PIECE);
                self.samples.resize(whole, 0);
            }
            if self.samples.len() >= PIECE {
                let samples = self.samples.drain(..PIECE).collect();
                let captured_us = self.begins_us;
                self.begins_us += lasts_us(PIECE);
                return Ok(Some(Piece {
                    captured_us,
                    samples,
                }));
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            match self.parts.recv_timeout(left.min(ENDS_AFTER)) {
                Ok((at, samples)) => {
                    if self.samples.is_empty() {
                        self.begins_us = at - lasts_us(samples.len());
                    }
                    self.samples.extend(samples);
                    self.came = Instant::now();
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(Error("the sound output is gone".into()));
                }
            }
        }
    }
}
