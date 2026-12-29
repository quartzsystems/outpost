// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What the viewer can switch on at the device. Each is undone when this is
//! dropped, and by Windows itself when the helper is gone.

use std::{
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use input::{Act, Hands};
use wire::remote::{SetSwitch, Switch, SwitchState, Switches as Said};

use crate::{helper::Do, kit::Kit, outgoing::Outgoing};

/// Windows locks a device whose policy says so when nobody has touched it for
/// some time, awake or not: this often somebody does.
const STIR_EVERY: Duration = Duration::from_secs(30);
const GIVEN_BACK: &str = "Somebody at the device pressed Ctrl+Alt+Del";

pub struct Switches {
    kit: Arc<dyn Kit>,
    out: Arc<Outgoing>,
    /// Where the cover says that it is lost.
    again: mpsc::Sender<Do>,
    cover: Option<Box<dyn Send>>,
    /// Which cover that is: one that was given up may still say something.
    covers: u64,
    awake: Option<Box<dyn Send>>,
    stirred: Instant,
    cannot_cover: String,
    /// The viewer is there to be told.
    viewing: bool,
}

impl Switches {
    pub fn new(kit: Arc<dyn Kit>, out: Arc<Outgoing>, again: mpsc::Sender<Do>) -> Self {
        let cannot_cover = kit.can_cover().err().unwrap_or_default();
        Self {
            kit,
            out,
            again,
            cover: None,
            covers: 0,
            awake: None,
            stirred: Instant::now(),
            cannot_cover,
            viewing: false,
        }
    }

    /// Says how all of them are. `ended` is one that went off by itself or did
    /// not go on, and why.
    fn say(&self, hands: &Hands, ended: Option<(Switch, String)>) {
        if !self.viewing {
            return;
        }
        let state = |switch: Switch, on: bool, unavailable: &str| SwitchState {
            switch: switch.into(),
            on,
            unavailable: unavailable.into(),
            ended: match &ended {
                Some((which, why)) if *which == switch => why.clone(),
                _ => String::new(),
            },
        };
        self.out.now(Said {
            states: vec![
                state(Switch::BlockInput, hands.is_blocking(), ""),
                state(
                    Switch::BlankScreens,
                    self.cover.is_some(),
                    &self.cannot_cover,
                ),
                state(Switch::StayAwake, self.awake.is_some(), ""),
            ],
        });
    }

    /// A viewer is there, for the first time or again.
    pub fn viewed(&mut self, hands: &Hands) {
        self.viewing = true;
        self.say(hands, None);
    }

    pub fn set(&mut self, set: SetSwitch, hands: &mut Hands) {
        let switch = set.switch();
        let done = match switch {
            Switch::BlockInput => hands.block(set.on).map_err(|e| e.0),
            Switch::BlankScreens => self.blank(set.on),
            Switch::StayAwake => self.keep_awake(set.on),
            // From a newer viewer.
            Switch::Unspecified => return,
        };
        if let Err(reason) = &done {
            tracing::warn!(?switch, reason, "a switch does not work");
        }
        self.say(hands, done.err().map(|reason| (switch, reason)));
    }

    fn blank(&mut self, on: bool) -> Result<(), String> {
        if !on || self.cover.is_some() {
            if !on {
                self.cover = None;
            }
            return Ok(());
        }
        if !self.cannot_cover.is_empty() {
            return Err(self.cannot_cover.clone());
        }
        self.covers += 1;
        let (again, which) = (self.again.clone(), self.covers);
        let lost = Box::new(move |reason| {
            let _ = again.send(Do::Uncovered(which, reason));
        });
        self.cover = Some(self.kit.cover(lost)?);
        Ok(())
    }

    fn keep_awake(&mut self, on: bool) -> Result<(), String> {
        if !on {
            self.awake = None;
        } else if self.awake.is_none() {
            self.awake = Some(self.kit.stay_awake()?);
        }
        Ok(())
    }

    /// The cover is not there any more.
    pub fn uncovered(&mut self, which: u64, reason: String, hands: &Hands) {
        if which == self.covers && self.cover.take().is_some() {
            tracing::warn!(reason, "the device's screens are not covered any more");
            self.say(hands, Some((Switch::BlankScreens, reason)));
        }
    }

    /// Looks whether all is as it should be. Called some times a second.
    pub fn look(&mut self, hands: &mut Hands) {
        if hands.was_unblocked() {
            self.say(hands, Some((Switch::BlockInput, GIVEN_BACK.into())));
        }
        if self.awake.is_some() && self.stirred.elapsed() > STIR_EVERY {
            self.stirred = Instant::now();
            // While the desktop changes hands it may not work, and need not.
            let _ = hands.act(Act::Stir);
        }
    }
}
