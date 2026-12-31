// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The technician's own screen, shown at the device in a window that whoever
//! is there can close.

use std::{
    sync::{
        Arc,
        mpsc::{self, RecvTimeoutError},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use session::frames::{Assembler, Frame};
use video::Decoder;
use wire::remote::{
    Codec, DeviceMessage, FramePart, FrameSeen, KeyFrameWanted, ShareEnded, ShareStarted,
    device_message::Body as Told, viewer_message::Body,
};

use crate::{
    kit::{Board, Kit},
    outgoing::Outgoing,
};

/// Without a picture for so long, one that needs none before it is asked for.
const PATIENCE: Duration = Duration::from_millis(500);
/// Nobody shares anything larger.
const LARGEST: u32 = 8192;

enum Tell {
    Heard(Body),
    /// Somebody at the device closed the window of this number.
    Closed(u64),
    End,
}

/// Shows it for as long as this is there.
pub struct Shown {
    tell: mpsc::Sender<Tell>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Shown {
    fn drop(&mut self) {
        let _ = self.tell.send(Tell::End);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Shown {
    pub fn new(kit: Arc<dyn Kit>, out: Arc<Outgoing>) -> Self {
        let (tell, told) = mpsc::channel();
        let again = tell.clone();
        let thread = thread::spawn(move || {
            let mut shower = Shower {
                kit,
                out,
                again,
                window: None,
                which: 0,
                closed: false,
                decoder: None,
                assembler: Assembler::default(),
                waits: false,
            };
            loop {
                let next = if shower.waits {
                    told.recv_timeout(PATIENCE)
                } else {
                    told.recv().map_err(|_| RecvTimeoutError::Disconnected)
                };
                match next {
                    Ok(Tell::Heard(body)) => shower.hear(body),
                    Ok(Tell::Closed(which)) => shower.closed(which),
                    Err(RecvTimeoutError::Timeout) => shower.ask(),
                    Ok(Tell::End) | Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        });
        Self {
            tell,
            thread: Some(thread),
        }
    }

    /// What the viewer says about it.
    pub fn heard(&self, body: Body) {
        let _ = self.tell.send(Tell::Heard(body));
    }
}

struct Shower {
    kit: Arc<dyn Kit>,
    out: Arc<Outgoing>,
    again: mpsc::Sender<Tell>,
    window: Option<Box<dyn Board>>,
    /// The window's number.
    which: u64,
    /// Somebody closed the last one.
    closed: bool,
    decoder: Option<Box<dyn Decoder>>,
    assembler: Assembler,
    /// For a picture that needs none before it.
    waits: bool,
}

impl Shower {
    fn hear(&mut self, body: Body) {
        match body {
            Body::ShareStarted(started) => {
                if let Err(reason) = self.start(&started) {
                    self.stop();
                    self.say(Told::ShareEnded(ShareEnded { reason }));
                }
            }
            Body::SharePart(part) => self.part(part),
            _ => self.stop(),
        }
    }

    fn stop(&mut self) {
        (self.window, self.decoder, self.waits) = (None, None, false);
    }

    /// An error without a reason: whoever is there does not want it.
    fn start(&mut self, started: &ShareStarted) -> Result<(), String> {
        let (width, height) = (started.width, started.height);
        if !(1..=LARGEST).contains(&width) || !(1..=LARGEST).contains(&height) {
            return Err("the picture has an odd size".into());
        }
        if started.again && self.closed {
            return Err(String::new());
        }
        self.closed = false;
        let codec = match started.codec() {
            Codec::H264 => video::Codec::H264,
            Codec::Tiles => video::Codec::Tiles,
            _ => video::Codec::Plain,
        };
        let decoder = video::decoder(codec, width, height, None, false).map_err(|e| e.0)?;
        self.decoder = Some(decoder);
        self.assembler = Assembler::default();
        self.waits = true;
        if self.window.is_none() {
            self.which += 1;
            let (again, which) = (self.again.clone(), self.which);
            let by = match started.by.trim() {
                "" => "The technician",
                by => by,
            };
            let title = format!("{by} is sharing their screen");
            let closes = Box::new(move || {
                let _ = again.send(Tell::Closed(which));
            });
            self.window = Some(self.kit.board(&title, closes)?);
        }
        if started.again {
            // The viewer does not know when it is another helper that goes on.
            self.ask();
        }
        Ok(())
    }

    fn closed(&mut self, which: u64) {
        if self.window.is_some() && which == self.which {
            self.stop();
            self.closed = true;
            self.say(Told::ShareEnded(ShareEnded::default()));
        }
    }

    fn say(&self, body: Told) {
        self.out.now(DeviceMessage { body: Some(body) });
    }

    fn ask(&self) {
        self.say(Told::ShareKeyFrameWanted(KeyFrameWanted::default()));
    }

    fn part(&mut self, part: FramePart) {
        // Of one that was on its way when this ended or began.
        let Ok(Some(frame)) = self.assembler.add(part) else {
            return;
        };
        if self.decoder.is_none() {
            return;
        }
        let number = frame.number;
        if let Err(error) = self.picture(&frame) {
            tracing::warn!(%error, "a picture of the technician's screen is not shown");
            self.waits = true;
            self.ask();
        }
        // Once it is shown: more are not to come than can be.
        let seen = FrameSeen { display: 0, number };
        self.say(Told::ShareSeen(seen));
    }

    fn picture(&mut self, frame: &Frame) -> Result<(), String> {
        let (Some(decoder), Some(window)) = (&mut self.decoder, &self.window) else {
            return Ok(());
        };
        if self.waits && !frame.key {
            return Ok(());
        }
        self.waits = false;
        if let Some(pixels) = decoder.decode(&frame.data).map_err(|e| e.0)? {
            window.show(pixels.to_memory().map_err(|e| e.to_string())?);
        }
        Ok(())
    }
}
