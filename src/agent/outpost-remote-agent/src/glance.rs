// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Small pictures of a display that nobody has asked to see whole, for as long
//! as somebody chooses between them.

use std::{
    sync::mpsc::{self, TryRecvError},
    thread,
    time::{Duration, Instant},
};

use capture::{Error, Picture};
use wire::remote::Preview;

use crate::{kit::Kit, outgoing::Outgoing};

/// Between two pictures.
const EVERY: Duration = Duration::from_secs(1);
const LOOK_EVERY: Duration = Duration::from_millis(50);
/// They are no wider than this.
const WIDEST: u32 = 320;
/// About as large as one may be.
const BYTES: usize = 12_000;

/// Sends them until `told` says that it is over.
pub fn run(kit: &dyn Kit, out: &Outgoing, id: u32, told: &mpsc::Receiver<()>) {
    while !is_over(told) {
        if let Err(error) = watch(kit, out, id, told) {
            // It shows an empty screen meanwhile, which says enough.
            tracing::debug!(%error, id, "no small picture of a display");
        }
        thread::sleep(LOOK_EVERY * 4);
    }
}

fn is_over(told: &mpsc::Receiver<()>) -> bool {
    told.try_recv() == Err(TryRecvError::Disconnected)
}

fn watch(kit: &dyn Kit, out: &Outgoing, id: u32, told: &mpsc::Receiver<()>) -> Result<(), Error> {
    let mut source = kit.open(id)?;
    let mut latest: Option<Picture> = None;
    let mut sent: Option<Instant> = None;
    while !is_over(told) {
        if let Some(picture) = source.next(LOOK_EVERY)?.picture {
            latest = Some(picture);
        }
        if sent.is_some_and(|at| at.elapsed() < EVERY) {
            continue;
        }
        let Some(picture) = latest.take() else {
            continue;
        };
        let small = picture
            .pixels
            .to_memory()?
            .smaller(picture.width.div_ceil(WIDEST));
        match video::tiles::alone(&small, BYTES) {
            Ok(data) => out.now(Preview {
                display: id,
                width: small.width,
                height: small.height,
                data,
            }),
            Err(error) => tracing::debug!(%error, id, "no small picture of a display"),
        }
        sent = Some(Instant::now());
    }
    Ok(())
}
