// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The screen, encoders and input of the desktop a helper is in.

use std::{
    process::{Child, Command, Stdio},
    sync::Arc,
};

use capture::{Bitmap, Device, Display, Error, Source, panel::Card};
use input::{
    Input,
    below::Below,
    clipboard::{Clipboard, Hear},
    sign_in::{self, Prompts},
};
use video::{Encoder, Settings};
use wire::remote::Can;

use super::NO_ACCESSIBILITY;
use crate::{
    abilities::sentence,
    kit::{Board, Closed, Kit, Lost, Pressed, Showing},
};

#[derive(Default)]
pub struct Screen;

impl Screen {
    pub fn new() -> Self {
        Self
    }
}

/// This desktop's.
pub fn kit() -> Arc<dyn Kit> {
    Arc::new(Screen::new())
}

impl Board for capture::Board {
    fn show(&self, picture: Arc<Bitmap>) {
        self.show(picture);
    }
}

/// Ends the program with this.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Kit for Screen {
    fn displays(&self) -> Result<Vec<Display>, Error> {
        if !capture::may_see() {
            return Err(Error::Failed(
                "the Mac shows its screen to nobody until Screen Recording is allowed for \
                 outpost-remote-agent there, in System Settings under Privacy & Security"
                    .into(),
            ));
        }
        capture::displays()
    }

    fn open(&self, display: u32) -> Result<Box<dyn Source>, Error> {
        capture::open(display)
    }

    fn encoder(
        &self,
        settings: Settings,
        device: Option<&Device>,
        software: bool,
        failed: &[String],
    ) -> Result<Box<dyn Encoder>, video::Error> {
        video::encoder(settings, device, software, failed)
    }

    fn can(&self, what: Can) -> Result<(), String> {
        match what {
            Can::Control | Can::TypeClipboard | Can::SendCredentials | Can::DropTargets
                if !input::may_act() =>
            {
                Err(NO_ACCESSIBILITY.into())
            }
            Can::BlockInput => input::can_block().map_err(|e| e.0),
            Can::BlankScreens => capture::can_cover().map_err(|e| sentence(&e.to_string())),
            Can::H264 if video::encoders().is_empty() => {
                Err("This device has no encoder of H.264.".into())
            }
            _ => Ok(()),
        }
    }

    fn input(&self) -> Box<dyn Input + Send> {
        input::open()
    }

    fn lock_screen(&self) -> Result<(), String> {
        input::lock_screen().map_err(|e| e.0)
    }

    fn cover(&self, lost: Lost) -> Result<Box<dyn Send>, String> {
        let cover = capture::Cover::new(lost).map_err(|e| e.to_string())?;
        Ok(Box::new(cover))
    }

    /// The system's own program for it, which ends with this process at the
    /// latest.
    fn stay_awake(&self) -> Result<Box<dyn Send>, String> {
        let child = Command::new("/usr/bin/caffeinate")
            .args(["-d", "-i", "-w", &std::process::id().to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        Ok(Box::new(Running(child.map_err(|e| e.to_string())?)))
    }

    fn clipboard(&self, hear: Hear) -> Result<Box<dyn Clipboard>, String> {
        input::clipboard::open(hear).map_err(|e| e.0)
    }

    fn listen(&self) -> Result<Box<dyn sound::Source>, String> {
        sound::listen().map_err(|e| e.0)
    }

    fn board(&self, title: &str, closed: Closed) -> Result<Box<dyn Board>, String> {
        let board = capture::Board::open(title, closed).map_err(|e| e.to_string())?;
        Ok(Box::new(board))
    }

    fn panel(&self, card: Card, pressed: Pressed) -> Result<Box<dyn Showing>, String> {
        crate::console::panel(card, pressed)
    }

    fn meets(&self) -> bool {
        true
    }

    fn prompts(&self) -> Box<dyn Prompts> {
        sign_in::open()
    }

    fn below(&self, x: i32, y: i32) -> Below {
        input::below::below(x, y)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::kit::HELPERS;

    #[test]
    fn every_ability_has_an_answer() {
        for can in HELPERS {
            if let Err(why) = Screen::new().can(can) {
                assert!(why.ends_with('.'), "{can:?}: {why}");
            }
        }
    }

    #[test]
    fn it_stays_awake_only_as_long_as_it_is_told_to() {
        let ours = || {
            let said = Command::new("pmset").args(["-g", "assertions"]).output();
            String::from_utf8_lossy(&said.unwrap().stdout).into_owned()
        };
        let awake = Screen::new().stay_awake().unwrap();
        let mine = format!(
            "caffeinate asserting on behalf of Process ID {}\n",
            std::process::id()
        );
        let has = |wanted: bool| {
            for _ in 0..50 {
                if ours().contains(&mine) == wanted {
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            false
        };
        assert!(has(true), "{}", ours());
        drop(awake);
        assert!(has(false), "{}", ours());
    }
}
