// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The real stage and kit on Windows: helpers in the session that has the
//! console, with this process's own rights, so that they see the sign-in
//! screen and requests for permission as well.

use std::io;

use capture::{Device, Display, Error, Source};
use input::Input;
use service::contained::{Program, start_in_session};
use video::{Encoder, Settings};

use crate::{
    kit::Kit,
    stage::{Helper, Stage},
};

pub struct Console;

impl Stage for Console {
    fn console(&self) -> Option<u32> {
        service::os::console_session()
    }

    fn start(&self, sent: u64, dropped: u64) -> io::Result<Helper> {
        let console = self
            .console()
            .ok_or_else(|| io::Error::other("nobody has the console"))?;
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
            console,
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
}
