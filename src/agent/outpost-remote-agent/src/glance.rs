// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Small pictures of a display that nobody has asked to see whole, for as long
//! as somebody chooses between them.

use std::{
    sync::{
        Arc,
        mpsc::{self, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};

use capture::{Error, Picture};
use wire::remote::Preview;

use crate::{
    kit::Kit,
    outgoing::Outgoing,
    shots::{self, Tell},
    show::Order,
};

/// Between two pictures.
const EVERY: Duration = Duration::from_secs(1);
const LOOK_EVERY: Duration = Duration::from_millis(50);
/// They are no wider than this.
const WIDEST: u32 = 320;
/// About as large as one may be.
const BYTES: usize = 12_000;

/// One display that is glanced at.
pub struct Glance {
    pub kit: Arc<dyn Kit>,
    pub out: Arc<Outgoing>,
    pub again: mpsc::Sender<Order>,
    pub told: mpsc::Receiver<Tell>,
    pub id: u32,
    /// Or only for a screenshot.
    pub previews: bool,
}

impl Glance {
    /// Sends them until it is told that it is over.
    pub fn run(self) {
        let mut shots = Vec::new();
        while self.goes_on(&mut shots) {
            if let Err(error) = self.watch(&mut shots) {
                // It shows an empty screen meanwhile, which says enough.
                tracing::debug!(%error, id = self.id, "no small picture of a display");
            }
            thread::sleep(LOOK_EVERY * 4);
        }
    }

    fn goes_on(&self, shots: &mut Vec<u32>) -> bool {
        loop {
            match self.told.try_recv() {
                Ok(Tell::Shot(number)) => shots.push(number),
                Ok(Tell::KeyFrame) => {}
                Err(e) => return e == TryRecvError::Empty,
            }
        }
    }

    fn watch(&self, shots: &mut Vec<u32>) -> Result<(), Error> {
        let mut source = self.kit.open(self.id)?;
        let mut latest: Option<Picture> = None;
        let mut fresh = false;
        let mut sent: Option<Instant> = None;
        while self.goes_on(shots) {
            if let Some(picture) = source.next(LOOK_EVERY)?.picture {
                latest = Some(picture);
                fresh = true;
            }
            let Some(picture) = &latest else { continue };
            for number in shots.drain(..) {
                shots::take(&self.out, &self.again, picture, number);
            }
            if !fresh || !self.previews || sent.is_some_and(|at| at.elapsed() < EVERY) {
                continue;
            }
            self.send(picture)?;
            (sent, fresh) = (Some(Instant::now()), false);
        }
        Ok(())
    }

    fn send(&self, picture: &Picture) -> Result<(), Error> {
        let id = self.id;
        let small = picture
            .pixels
            .to_memory()?
            .smaller(picture.width.div_ceil(WIDEST));
        match video::tiles::alone(&small, BYTES) {
            Ok(data) => self.out.now(Preview {
                display: id,
                width: small.width,
                height: small.height,
                data,
            }),
            Err(error) => tracing::debug!(%error, id, "no small picture of a display"),
        }
        Ok(())
    }
}
