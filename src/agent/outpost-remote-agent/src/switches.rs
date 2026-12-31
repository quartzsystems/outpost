// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What the viewer can switch on at the device. Each is undone when this is
//! dropped, and by Windows itself when the helper is gone.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use input::{
    Act, Hands,
    clipboard::{Clipboard, Copied, Put},
};
use session::{
    blob::{Blob, Blobs},
    text::Texts,
};
use wire::remote::{
    BlobPart, ClipboardPart, Notice, SetSwitch, Switch, SwitchState, Switches as Said,
    blob_part::Kind,
};

use crate::{hearing::Hearing, helper::Do, kit::Kit, outgoing::Outgoing};

/// Windows locks a device whose policy says so when nobody has touched it for
/// some time, awake or not: this often somebody does.
const STIR_EVERY: Duration = Duration::from_secs(30);

/// The helper's. Printing is the service's.
const OURS: [Switch; 5] = [
    Switch::BlockInput,
    Switch::BlankScreens,
    Switch::StayAwake,
    Switch::ShareClipboard,
    Switch::Sound,
];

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
    clipboard: Option<Box<dyn Clipboard>>,
    /// Whether anybody said that it is to be shared or not.
    clipboard_set: bool,
    coming: Texts,
    pictures: Blobs,
    /// The viewer takes pictures as well: it is not an older one.
    takes_pictures: Arc<AtomicBool>,
    sound: Option<Hearing>,
    /// Those this device does not have, and why.
    cannot: Vec<(Switch, String)>,
    /// The viewer is there to be told.
    viewing: bool,
}

impl Switches {
    pub fn new(kit: Arc<dyn Kit>, out: Arc<Outgoing>, again: mpsc::Sender<Do>) -> Self {
        Self {
            kit,
            out,
            again,
            cover: None,
            covers: 0,
            awake: None,
            stirred: Instant::now(),
            clipboard: None,
            clipboard_set: false,
            coming: Texts::default(),
            pictures: Blobs::default(),
            takes_pictures: Arc::default(),
            sound: None,
            cannot: Vec::new(),
            viewing: false,
        }
    }

    /// Says how all of them are. `ended` is one that went off by itself or did
    /// not go on, and why.
    fn say(&self, hands: &Hands, ended: Option<(Switch, String)>) {
        if !self.viewing {
            return;
        }
        let state = |switch: Switch, on: bool| SwitchState {
            switch: switch.into(),
            on,
            unavailable: self.cannot(switch).unwrap_or_default().to_owned(),
            ended: match &ended {
                Some((which, why)) if *which == switch => why.clone(),
                _ => String::new(),
            },
        };
        self.out.now(Said {
            states: vec![
                state(Switch::BlockInput, hands.is_blocking()),
                state(Switch::BlankScreens, self.cover.is_some()),
                state(Switch::StayAwake, self.awake.is_some()),
                state(Switch::ShareClipboard, self.clipboard.is_some()),
                state(Switch::Sound, self.sound.is_some()),
            ],
        });
    }

    fn cannot(&self, switch: Switch) -> Option<&str> {
        let why = self.cannot.iter().find(|(which, _)| *which == switch);
        why.map(|(_, why)| why.as_str())
    }

    /// A viewer is there, for the first time or again.
    pub fn viewed(&mut self, hands: &Hands, takes_pictures: bool) {
        self.viewing = true;
        self.coming = Texts::default();
        self.pictures = Blobs::default();
        self.takes_pictures.store(takes_pictures, Ordering::Relaxed);
        let why = |s: Switch| Some((s, self.kit.can(s.can()).err()?));
        self.cannot = OURS.into_iter().filter_map(why).collect();
        let mut ended = None;
        if !self.clipboard_set && self.cannot(Switch::ShareClipboard).is_none() {
            // The only one that is on by itself.
            let done = self.share_clipboard(true);
            ended = done.err().map(|reason| (Switch::ShareClipboard, reason));
        }
        self.say(hands, ended);
    }

    pub fn set(&mut self, set: SetSwitch, hands: &mut Hands) {
        let switch = set.switch();
        // Asked now: switches go along to another helper before anybody has looked
        // at it.
        let can = if set.on {
            self.kit.can(switch.can())
        } else {
            Ok(())
        };
        let done = match switch {
            _ if can.is_err() => can,
            Switch::BlockInput => hands.block(set.on).map_err(|e| e.0),
            Switch::BlankScreens => self.blank(set.on),
            Switch::StayAwake => self.keep_awake(set.on),
            Switch::ShareClipboard => self.share_clipboard(set.on),
            Switch::Sound => self.hear(set.on),
            // The service's, or from a newer viewer.
            Switch::Printing | Switch::Unspecified => return,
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

    fn hear(&mut self, on: bool) -> Result<(), String> {
        if !on {
            self.sound = None;
        } else if self.sound.is_none() {
            self.sound = Some(Hearing::begin(self.kit.clone(), self.out.clone())?);
        }
        Ok(())
    }

    fn share_clipboard(&mut self, on: bool) -> Result<(), String> {
        self.clipboard_set = true;
        if !on {
            self.clipboard = None;
        } else if self.clipboard.is_none() {
            let (out, takes_pictures) = (self.out.clone(), self.takes_pictures.clone());
            let hear = Box::new(move |copied| {
                let text = match copied {
                    Copied::Text(text) => return out.text(text),
                    Copied::Picture(_) | Copied::PictureTooLarge
                        if !takes_pictures.load(Ordering::Relaxed) =>
                    {
                        return;
                    }
                    Copied::Picture(png) => return out.picture(png),
                    Copied::PictureTooLarge => {
                        "The picture copied at the device is larger than 20 MB, so it is not \
                         shared."
                            .to_owned()
                    }
                    Copied::TooLarge => {
                        "What was copied at the device is larger than 1 MB, so it is not shared."
                            .to_owned()
                    }
                    Copied::Failed(why) => {
                        format!("What was copied is not on the device's clipboard: {why}.")
                    }
                };
                out.now(Notice { text });
            });
            self.clipboard = Some(self.kit.clipboard(hear)?);
        }
        Ok(())
    }

    /// Something was copied at the viewer.
    pub fn copied(&mut self, part: &ClipboardPart) {
        let Some(clipboard) = &self.clipboard else {
            return;
        };
        if let Some(text) = self.coming.add(part) {
            clipboard.put(Put::Text(text));
        }
    }

    /// Or a picture was.
    pub fn copied_picture(&mut self, part: BlobPart) {
        if part.kind() != Kind::ClipboardPicture {
            return;
        }
        let Some(clipboard) = &self.clipboard else {
            return;
        };
        if let Some(Blob { data, .. }) = self.pictures.add(part) {
            clipboard.put(Put::Picture(data.into()));
        }
    }

    /// The cover is not there any more.
    pub fn uncovered(&mut self, which: u64, reason: String, hands: &Hands) {
        if which == self.covers && self.cover.take().is_some() {
            tracing::warn!(reason, "the device's screens are not covered any more");
            self.say(hands, Some((Switch::BlankScreens, reason)));
        }
    }

    /// Whether the device's screens are covered.
    pub fn covers(&self) -> bool {
        self.cover.is_some()
    }

    /// Looks whether all is as it should be. Called some times a second.
    pub fn look(&mut self, hands: &mut Hands) {
        if hands.was_unblocked() {
            self.say(hands, Some((Switch::BlockInput, input::GIVEN_BACK.into())));
        }
        if self.awake.is_some() && self.stirred.elapsed() > STIR_EVERY {
            self.stirred = Instant::now();
            // While the desktop changes hands it may not work, and need not.
            let _ = hands.act(Act::Stir);
        }
    }
}
