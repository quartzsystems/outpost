// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The installer: one program per system that carries both agents, enrolls
//! the device and removes everything again.
//!
//! It is the same file for every company. The server's address and the
//! enrollment token come from its arguments, from its own file name or from
//! whoever runs it ([`args`]).

mod args;
mod enroll;
mod install;
mod places;
mod uninstall;

use std::{
    io::{self, BufRead, IsTerminal, Write},
    process::ExitCode,
};

use args::{Command, Options};
use service::{Places, SERVICES};

/// What the user is told when something fails: one clear line.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct Failure(String);

impl Failure {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl From<link::Error> for Failure {
    fn from(e: link::Error) -> Self {
        Self(e.to_string())
    }
}

impl From<service::Error> for Failure {
    fn from(e: service::Error) -> Self {
        Self(e.to_string())
    }
}

/// Adds what was being done to an error.
trait Doing<T> {
    fn doing(self, what: impl std::fmt::Display) -> Result<T, Failure>;
}

impl<T, E: std::fmt::Display> Doing<T> for Result<T, E> {
    fn doing(self, what: impl std::fmt::Display) -> Result<T, Failure> {
        self.map_err(|e| Failure(format!("{what}: {e}")))
    }
}

/// The two agents' programs, in the order of [`SERVICES`].
static AGENTS: Option<[&[u8]; 2]> = include!(concat!(env!("OUT_DIR"), "/agents.rs"));

/// The agents this installer carries, or in a build that carries none, the
/// ones beside it.
fn agents() -> Result<[Vec<u8>; 2], Failure> {
    if let Some(agents) = AGENTS {
        return Ok(agents.map(<[u8]>::to_vec));
    }
    let me = std::env::current_exe().doing("finding the agents")?;
    let read = |service: &service::Service| {
        let file = me.with_file_name(service::executable(service.program));
        std::fs::read(&file).doing(file.display())
    };
    Ok([read(&SERVICES[0])?, read(&SERVICES[1])?])
}

/// Talks to whoever runs the installer.
#[derive(Debug, Clone, Copy)]
struct Voice {
    silent: bool,
}

impl Voice {
    fn say(self, line: &str) {
        if !self.silent {
            println!("{line}");
        }
    }

    /// Whether there is anybody to ask.
    fn can_ask(self) -> bool {
        !self.silent && io::stdin().is_terminal()
    }

    fn ask(self, question: &str) -> Result<String, Failure> {
        print!("{question} ");
        let mut answer = String::new();
        io::stdout()
            .flush()
            .and_then(|()| io::stdin().lock().read_line(&mut answer))
            .doing("reading the answer")?;
        Ok(answer.trim().to_owned())
    }
}

const USAGE: &str = "\
Installs the Outpost agents on this device and connects it to Outpost.

  outpost-setup [install] [--url URL --token TOKEN] [--silent]
  outpost-setup uninstall [--silent]
  outpost-setup --version

Without --url and --token they are taken from this program's file name, as
downloaded from Outpost, or asked for.";

pub fn main() -> ExitCode {
    let options = match Options::parse(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(e) => {
            eprintln!("outpost-setup: {e}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let voice = Voice {
        silent: options.silent,
    };
    let result = match options.command {
        Command::Version => {
            println!("outpost-setup {}", release::LONG_VERSION);
            return ExitCode::SUCCESS;
        }
        Command::Help => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        _ if !service::is_administrator() => Err(Failure::new(if cfg!(windows) {
            "this needs administrator rights: run it as an administrator"
        } else {
            "this needs root rights: run it with sudo"
        })),
        Command::Install => tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .doing("starting")
            .and_then(|runtime| {
                runtime.block_on(install::run(&options, voice, &Places::standard()))
            }),
        Command::Uninstall => uninstall::run(voice, &Places::standard()),
    };
    let code = match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("outpost-setup: {e}");
            ExitCode::FAILURE
        }
    };
    // Started with a double click, its window would be gone at once.
    if cfg!(windows) && std::env::args_os().len() == 1 && voice.can_ask() {
        let _ = voice.ask("\nPress Enter to close this window.");
    }
    code
}
