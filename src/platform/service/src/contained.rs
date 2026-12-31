// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Programs that are ended together with everything they started: a job
//! object on Windows, a process group on macOS and Linux and, under systemd,
//! a unit of its own.
//!
//! The agent's own unit is sandboxed, and so would be whatever it starts. A
//! transient unit is started by systemd itself, outside of that. It also needs
//! no change to the unit file of agents that are installed already, which
//! updates do not touch.

#[cfg(unix)]
#[path = "contained_unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "contained_windows.rs"]
mod platform;

use std::{
    io::{self, Read},
    path::PathBuf,
    thread,
};

use tokio::sync::mpsc;

#[cfg(windows)]
pub use platform::{Started, start_as_person, start_in_console, start_in_session};
#[cfg(target_os = "linux")]
pub use platform::{end_unit, has_units};
#[cfg(windows)]
pub(crate) use platform::{own_session, person_of};

/// A program to run, as the account this one runs as.
#[derive(Debug, Clone, Default)]
pub struct Program {
    pub program: PathBuf,
    pub arguments: Vec<String>,
    /// Added to the command line as it is: `cmd.exe` has rules of its own.
    #[cfg(windows)]
    pub raw: String,
    /// Beside this process's own.
    pub environment: Vec<(String, String)>,
    pub directory: PathBuf,
    /// Under systemd the name of its unit, and a directory for what must not
    /// be on a command line. Elsewhere unused.
    pub unit: String,
    pub private: PathBuf,
}

/// Pieces of output that wait to be read. When there are more, the program
/// waits.
const WAITING: usize = 16;
const PIECE: usize = 16 << 10;

/// A running program.
pub struct Contained {
    running: platform::Running,
    /// What it and everything it started print, standard output and error
    /// together. Ends when the last of them has closed it.
    pub output: mpsc::Receiver<Vec<u8>>,
}

impl Contained {
    /// Starts a program without input.
    pub fn start(program: &Program) -> io::Result<Self> {
        let (reader, writer) = io::pipe()?;
        let running = platform::start(program, writer)?;
        let (sender, output) = mpsc::channel(WAITING);
        // A thread, since a read cannot be called off. It ends with the
        // output, or with the next of it that nobody wants.
        thread::Builder::new()
            .name("output".into())
            .stack_size(64 << 10)
            .spawn(move || read(reader, &sender))?;
        Ok(Self { running, output })
    }

    /// Waits until the program itself has ended; its exit code. Others that
    /// it started may go on.
    pub async fn wait(&mut self) -> io::Result<i32> {
        self.running.wait().await
    }

    /// Ends the program and everything it started, and returns once they are
    /// gone.
    pub async fn end(&mut self) {
        self.running.end().await;
    }

    /// Leaves alone what the program left running. Without this it is ended
    /// when this is dropped, and with this process.
    pub fn release(&mut self) {
        self.running.release();
    }
}

fn read(mut from: io::PipeReader, to: &mpsc::Sender<Vec<u8>>) {
    let mut piece = vec![0; PIECE];
    loop {
        match from.read(&mut piece) {
            Ok(0) => return,
            Ok(n) => {
                if to.blocking_send(piece[..n].to_vec()).is_err() {
                    return;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::time::{Duration, Instant};

    use super::*;

    #[cfg(windows)]
    fn shell(script: &str) -> Program {
        let system = std::env::var("SystemRoot").unwrap();
        Program {
            program: format!(r"{system}\System32\cmd.exe").into(),
            raw: format!("/d /s /c \"{script}\""),
            directory: std::env::temp_dir(),
            ..Program::default()
        }
    }

    #[cfg(unix)]
    fn shell(script: &str) -> Program {
        Program {
            program: "/bin/sh".into(),
            arguments: vec!["-c".into(), script.into()],
            directory: "/".into(),
            ..Program::default()
        }
    }

    async fn all(c: &mut Contained) -> String {
        let mut bytes = Vec::new();
        while let Some(piece) = c.output.recv().await {
            bytes.extend(piece);
        }
        String::from_utf8_lossy(&bytes).replace('\r', "")
    }

    #[tokio::test]
    async fn output_the_environment_and_the_exit_code_come_through() {
        let script = if cfg!(windows) {
            "echo one& echo two>&2& echo %OUTPOST_X%& exit 7"
        } else {
            "echo one; echo two >&2; echo \"$OUTPOST_X\"; exit 7"
        };
        let mut program = shell(script);
        let value = "a b=\"c\" \u{e9} $HOME";
        program.environment = vec![("OUTPOST_X".into(), value.into())];
        let mut c = Contained::start(&program).unwrap();
        assert_eq!(c.wait().await.unwrap(), 7);
        // Asked again it is the same.
        assert_eq!(c.wait().await.unwrap(), 7);
        let printed = all(&mut c).await;
        let lines: Vec<_> = printed.lines().map(str::trim_end).collect();
        assert_eq!(lines[..2], ["one", "two"]);
        // cmd.exe writes in the console's code page.
        if cfg!(unix) {
            assert_eq!(lines[2], value);
        } else {
            assert!(lines[2].starts_with("a b=\"c\""), "{printed}");
        }
        let mut missing = shell("");
        missing.program = "/no/such/program".into();
        assert!(Contained::start(&missing).is_err());
    }

    /// Prints something every 100 ms from a process that a process started.
    const NESTED: &str = if cfg!(windows) {
        "start /b cmd /d /c \"for /l %i in (1,1,600) do @(echo tick& ping -n 2 -w 100 127.0.0.1>nul)\" & ping -n 60 127.0.0.1>nul"
    } else {
        "(while :; do echo tick; sleep 0.1; done) & sleep 60"
    };

    #[tokio::test]
    async fn everything_it_started_ends_with_it() {
        let mut c = Contained::start(&shell(NESTED)).unwrap();
        assert!(c.output.recv().await.is_some());
        let began = Instant::now();
        c.end().await;
        // Their output ends only when all of them are gone.
        tokio::time::timeout(Duration::from_secs(5), all(&mut c))
            .await
            .unwrap();
        assert!(began.elapsed() < Duration::from_secs(5));

        let mut c = Contained::start(&shell(NESTED)).unwrap();
        assert!(c.output.recv().await.is_some());
        let (_, nothing) = mpsc::channel(1);
        let mut output = std::mem::replace(&mut c.output, nothing);
        drop(c);
        let ended = async { while output.recv().await.is_some() {} };
        tokio::time::timeout(Duration::from_secs(5), ended)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn what_it_leaves_running_is_left_alone() {
        let script = if cfg!(windows) {
            "start /b cmd /d /c \"ping -n 2 127.0.0.1>nul& echo late\" & exit 0"
        } else {
            "(sleep 1; echo late) & exit 0"
        };
        let mut c = Contained::start(&shell(script)).unwrap();
        assert_eq!(c.wait().await.unwrap(), 0);
        c.release();
        let (_, nothing) = mpsc::channel(1);
        let mut output = std::mem::replace(&mut c.output, nothing);
        drop(c);
        let late = output.recv().await.unwrap();
        assert!(String::from_utf8_lossy(&late).contains("late"));
    }

    #[tokio::test]
    async fn a_program_that_nobody_reads_waits() {
        let script = if cfg!(windows) {
            "for /l %i in (1,1,200000) do @echo 0123456789012345678901234567890123456789"
        } else {
            "yes 0123456789012345678901234567890123456789 | head -n 200000"
        };
        let mut c = Contained::start(&shell(script)).unwrap();
        let early = tokio::time::timeout(Duration::from_millis(500), c.wait()).await;
        assert!(early.is_err());
        // Enough: ending it does not need it to be read.
        c.end().await;
    }
}
