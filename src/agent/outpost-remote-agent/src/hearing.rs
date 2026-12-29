// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What the device plays, on its way to the viewer while Device Sound is on.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

use sound::{Packer, Source};
use wire::remote::SoundPart;

use crate::{kit::Kit, outgoing::Outgoing};

const LOOK_EVERY: Duration = Duration::from_millis(100);
/// Before an output that is gone is looked for again.
const AGAIN: Duration = Duration::from_millis(500);
/// Bits each second: as good as anybody hears, and still good where the line
/// is narrow.
const FINE: u32 = 128_000;
const NARROW: u32 = 48_000;
/// So many silent pieces in a row are still sent: silence within music is a
/// part of it.
const SILENT: u32 = 10;

/// Listens until it is dropped.
pub struct Hearing(Arc<AtomicBool>);

impl Hearing {
    pub fn begin(kit: Arc<dyn Kit>, out: Arc<Outgoing>) -> Result<Self, String> {
        let over = Arc::new(AtomicBool::new(false));
        let (say, said) = mpsc::channel();
        let this = Self(over.clone());
        thread::spawn(move || {
            let packer = Packer::new(FINE).map_err(|e| e.0);
            let (mut source, packer) = match (kit.listen(), packer) {
                (Ok(source), Ok(packer)) => (source, packer),
                (Err(e), _) | (_, Err(e)) => {
                    let _ = say.send(Err(e));
                    return;
                }
            };
            let _ = say.send(Ok(()));
            let mut sender = Sender {
                out,
                over,
                packer,
                bits: FINE,
                number: 0,
                silent: SILENT,
            };
            loop {
                match sender.send(&mut *source) {
                    Ok(()) => return,
                    Err(reason) => tracing::info!(reason, "listening again"),
                }
                // Somebody has plugged something in or out, perhaps.
                source = loop {
                    thread::sleep(AGAIN);
                    if sender.is_over() {
                        return;
                    }
                    if let Ok(source) = kit.listen() {
                        break source;
                    }
                };
            }
        });
        said.recv().map_err(|e| e.to_string())??;
        Ok(this)
    }
}

impl Drop for Hearing {
    /// Not waited for: input is not to wait for it either.
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

struct Sender {
    out: Arc<Outgoing>,
    over: Arc<AtomicBool>,
    packer: Packer,
    bits: u32,
    number: u64,
    /// So many silent pieces were there in a row.
    silent: u32,
}

impl Sender {
    fn is_over(&self) -> bool {
        self.over.load(Ordering::Relaxed)
    }

    /// Until it is over, or the output is gone.
    fn send(&mut self, source: &mut dyn Source) -> Result<(), String> {
        while !self.is_over() {
            let Some(piece) = source.next(LOOK_EVERY).map_err(|e| e.0)? else {
                self.silent = SILENT;
                continue;
            };
            let after_silence = self.silent >= SILENT;
            self.silent = if piece.is_silent() {
                self.silent.saturating_add(1)
            } else {
                0
            };
            if self.silent >= SILENT {
                continue;
            }
            let bits = if self.out.is_narrow() { NARROW } else { FINE };
            if bits != std::mem::replace(&mut self.bits, bits) {
                self.packer.set_rate(bits).map_err(|e| e.0)?;
            }
            let data = self.packer.pack(&piece.samples).map_err(|e| e.0)?;
            self.number += 1;
            if !self.is_over() {
                self.out.sound(SoundPart {
                    number: self.number,
                    captured_us: piece.captured_us,
                    data: data.into(),
                    after_silence,
                });
            }
        }
        Ok(())
    }
}
