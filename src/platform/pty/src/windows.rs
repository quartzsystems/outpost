// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

#![allow(unsafe_code)]

use std::{
    io::{self, PipeReader, PipeWriter},
    os::windows::io::AsRawHandle,
    path::PathBuf,
    thread,
};

use service::contained::{Program, Started, start_in_console};
use windows_sys::Win32::System::Console::{
    COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole,
    SetConsoleCtrlHandler,
};

use crate::{Shell, Size};

/// An open pseudo console.
struct Console(HPCON);

impl Drop for Console {
    fn drop(&mut self) {
        let console = self.0;
        // On some versions of Windows this waits until everything it shows
        // was read, which is for another thread to do.
        let close = move || {
            // SAFETY: it was open, and nothing uses it after its owner.
            unsafe { ClosePseudoConsole(console) }
        };
        if let Err(e) = thread::Builder::new().name("console".into()).spawn(close) {
            // It then stays open until this process ends.
            drop(e);
        }
    }
}

pub struct Terminal {
    shell: Started,
    console: Option<Console>,
}

fn coord(size: Size) -> COORD {
    COORD {
        X: i16::try_from(size.columns).unwrap_or(i16::MAX),
        Y: i16::try_from(size.rows).unwrap_or(i16::MAX),
    }
}

fn check(result: i32) -> io::Result<()> {
    if result < 0 {
        return Err(io::Error::other(format!(
            "the pseudo console failed with {result:#x}"
        )));
    }
    Ok(())
}

impl Terminal {
    pub fn open(shell: Shell, size: Size, _: &str) -> io::Result<(Self, PipeReader, PipeWriter)> {
        let (typed, input) = io::pipe()?;
        let (output, shown) = io::pipe()?;
        let mut handle: HPCON = 0;
        // SAFETY: both pipes are open until this returns, after which the
        // console has its own handles to them; `handle` is a live variable.
        check(unsafe {
            CreatePseudoConsole(
                coord(size),
                typed.as_raw_handle(),
                shown.as_raw_handle(),
                0,
                &raw mut handle,
            )
        })?;
        let console = Console(handle);
        drop((typed, shown));

        let variable = |name: &str, or: &str| std::env::var(name).unwrap_or_else(|_| or.into());
        let system = PathBuf::from(variable("SystemRoot", r"C:\Windows")).join("System32");
        let mut program = Program {
            directory: (variable("SystemDrive", "C:") + r"\").into(),
            ..Program::default()
        };
        if shell == Shell::CommandPrompt {
            program.program = system.join("cmd.exe");
        } else {
            program.program = system.join(r"WindowsPowerShell\v1.0\powershell.exe");
            program.arguments = vec!["-NoLogo".into()];
        }
        // A process that was started to ignore Ctrl+C hands that down, and
        // the shell would never see it.
        // SAFETY: without a handler this only sets that flag of ours.
        unsafe { SetConsoleCtrlHandler(None, 0) };
        // SAFETY: `console` is open until after this returned.
        let shell = unsafe { start_in_console(&program, console.0) }?;
        let terminal = Self {
            shell,
            console: Some(console),
        };
        Ok((terminal, output, input))
    }

    pub fn resize(&self, size: Size) -> io::Result<()> {
        match &self.console {
            // SAFETY: the console is open.
            Some(console) => check(unsafe { ResizePseudoConsole(console.0, coord(size)) }),
            None => Ok(()),
        }
    }

    pub async fn wait(&mut self) {
        // An error means that nobody would ever know: then it is over, too.
        let _ = self.shell.wait().await;
    }

    pub async fn end(&mut self) {
        self.shell.end().await;
        self.console = None;
    }
}
