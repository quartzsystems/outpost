// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The real stage and kit on Windows: helpers in one of its sessions, with this process's own rights, so that they see the sign-in
//! screen and requests for permission as well.

use std::io;

use capture::{Device, Display, Error, Source};
use input::{
    Input,
    clipboard::{Clipboard, Hear},
};
use service::contained::{Program, start_in_session};
use video::{Encoder, Settings};
use wire::remote::LogonSession;

use crate::{
    kit::{Kit, Lost},
    stage::{Helper, Stage},
};

pub struct Console;

impl Stage for Console {
    fn console(&self) -> Option<u32> {
        service::os::console_session()
    }

    fn sessions(&self) -> Vec<LogonSession> {
        let all = service::os::sessions().unwrap_or_default();
        // Whoever is at the device's screen would lose it to another.
        let taken = all.iter().find(|s| s.console && s.active);
        let taken = taken.and_then(|s| s.user.clone());
        let described = |s: &service::os::Session| LogonSession {
            id: s.id,
            user: s.user.clone().unwrap_or_default(),
            console: s.console,
            active: s.active,
            unavailable: match &taken {
                Some(user) if !s.active && !s.console => {
                    format!("It would take the device's screen from {user}, who is using it.")
                }
                _ => String::new(),
            },
        };
        all.iter().map(described).collect()
    }

    /// Windows draws nothing for a session that nobody sees: it is given the
    /// device's own screen for as long as it is shown.
    fn enter(&self, session: u32) -> Result<(), String> {
        service::os::to_console(session).map_err(|e| e.to_string())
    }

    fn leave(&self, session: u32) {
        if let Err(error) = service::os::disconnect(session) {
            tracing::warn!(%error, session, "a logon session stays connected");
        }
    }

    fn start(&self, session: u32, sent: u64, dropped: u64) -> io::Result<Helper> {
        let program = std::env::current_exe()?;
        let (theirs, to) = io::pipe()?;
        let (from, output) = io::pipe()?;
        let helper = start_in_session(
            &Program {
                directory: program.parent().map(Into::into).unwrap_or_default(),
                program,
                arguments: vec!["helper".into(), sent.to_string(), dropped.to_string()],
                ..Program::default()
            },
            session,
            theirs,
            output,
        )?;
        Ok(Helper {
            to: Box::new(to),
            from: Box::new(from),
            guard: Box::new(helper),
        })
    }

    fn secure_attention(&self) -> Result<(), String> {
        service::attention::send()
    }
}

/// This session's screen, encoders and input.
pub struct Screen;

impl Screen {
    pub fn new() -> Self {
        capture::prepare();
        Self
    }
}

impl Kit for Screen {
    fn displays(&self) -> Result<Vec<Display>, Error> {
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

    fn input(&self) -> Box<dyn Input + Send> {
        input::open()
    }

    fn can_cover(&self) -> Result<(), String> {
        if capture::can_cover() {
            Ok(())
        } else {
            Err("Needs Windows 10 version 2004 or later on the device.".into())
        }
    }

    fn cover(&self, lost: Lost) -> Result<Box<dyn Send>, String> {
        let cover = capture::Cover::new(lost).map_err(|e| e.to_string())?;
        Ok(Box::new(cover))
    }

    fn stay_awake(&self) -> Result<Box<dyn Send>, String> {
        let awake = service::awake::Awake::new().map_err(|e| e.to_string())?;
        Ok(Box::new(awake))
    }

    fn clipboard(&self, hear: Hear) -> Result<Box<dyn Clipboard>, String> {
        input::clipboard::open(hear).map_err(|e| e.0)
    }
}
