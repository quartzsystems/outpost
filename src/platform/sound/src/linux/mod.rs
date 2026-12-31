// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! PulseAudio's protocol, which PipeWire speaks as well: spoken here, without
//! any library of the system's.

mod listen;
mod play;

use std::time::Duration;

pub use listen::{can_listen, listen};
pub use play::Player;
use pollster::block_on;
use pulseaudio::{
    Client,
    protocol::{ChannelMap, SampleFormat, SampleSpec, ServerInfo},
};

use crate::{CHANNELS, Error, RATE};

/// How often it is looked whether another output is the default one now.
const CHECK_EVERY: Duration = Duration::from_secs(1);

fn failed(what: &str) -> impl Fn(pulseaudio::ClientError) -> Error + '_ {
    move |e| Error(format!("{what}: {e}"))
}

/// The sound server of whoever this runs for.
fn server() -> Result<Client, Error> {
    Client::from_env(c"Outpost").map_err(|e| Error(format!("there is no sound server: {e}")))
}

/// Which output is the default one now.
fn output(server: &Client) -> Result<Vec<u8>, Error> {
    let ServerInfo {
        default_sink_name, ..
    } = block_on(server.server_info()).map_err(failed("the sound server"))?;
    default_sink_name
        .map(|name| name.into_bytes())
        // What stands in for one where there is none.
        .filter(|name| !name.is_empty() && name != b"auto_null")
        .ok_or_else(|| Error("there is no sound output".into()))
}

fn spec() -> SampleSpec {
    SampleSpec {
        format: SampleFormat::S16Le,
        channels: CHANNELS as u8,
        sample_rate: RATE,
    }
}

fn channels() -> ChannelMap {
    ChannelMap::stereo()
}

/// So many bytes are heard for so long.
fn bytes(time: Duration) -> u32 {
    let frames = time.as_micros() * u128::from(RATE) / 1_000_000;
    u32::try_from(frames * CHANNELS as u128 * 2).unwrap_or(u32::MAX)
}
