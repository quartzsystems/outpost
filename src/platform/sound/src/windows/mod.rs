// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! WASAPI, shared with everybody else who plays something.

#![allow(unsafe_code)]

mod listen;
mod play;

use windows::Win32::{
    Media::Audio::{
        IAudioClient, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, WAVE_FORMAT_PCM,
        WAVEFORMATEX, eConsole, eRender,
    },
    System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
        CoUninitialize,
    },
};

pub use listen::{can_listen, listen};
pub use play::Player;

use crate::{CHANNELS, Error, RATE};

fn failed(what: &str) -> impl Fn(windows::core::Error) -> Error + '_ {
    move |e| Error(format!("{what}: {}", e.message()))
}

/// COM on this thread, for as long as it is there.
struct Com(bool);

impl Com {
    fn enter() -> Self {
        // SAFETY: no arguments that have to stay. Undone on this thread, once
        // for each time it worked: what holds one never leaves its thread.
        Self(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: as above.
            unsafe { CoUninitialize() };
        }
    }
}

/// Knows which output is the default one now.
struct Outputs(IMMDeviceEnumerator);

impl Outputs {
    fn new() -> Result<Self, Error> {
        // SAFETY: COM is entered on this thread; the class and the interface
        // are the documented pair.
        let made = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) };
        made.map(Self).map_err(failed("Windows has no sound"))
    }

    fn default(&self) -> Result<(IMMDevice, String), Error> {
        // SAFETY: a live interface; the text it gives is copied and then freed
        // the way it is to be.
        unsafe {
            let device = self
                .0
                .GetDefaultAudioEndpoint(eRender, eConsole)
                .map_err(|_| Error("there is no sound output".into()))?;
            let id = device.GetId().map_err(failed("the sound output"))?;
            let text = id.to_string().unwrap_or_default();
            CoTaskMemFree(Some(id.0.cast_const().cast()));
            Ok((device, text))
        }
    }
}

fn client(device: &IMMDevice) -> Result<IAudioClient, Error> {
    // SAFETY: a live interface, and no parameters.
    let made = unsafe { device.Activate(CLSCTX_ALL, None) };
    made.map_err(failed("the sound output"))
}

/// Ours, which Windows makes of whatever the output has.
#[allow(clippy::cast_possible_truncation)]
fn format() -> WAVEFORMATEX {
    let frame = CHANNELS as u16 * 2;
    WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: CHANNELS as u16,
        nSamplesPerSec: RATE,
        nAvgBytesPerSec: RATE * u32::from(frame),
        nBlockAlign: frame,
        wBitsPerSample: 16,
        cbSize: 0,
    }
}
