// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! `outpost-tray`: the icon in the tray of whoever is signed in, and its menu.
//!
//! `outpost-agent` starts it with that person's rights. It shows what it is
//! told on its standard input, ends with that, and opens links. Who is
//! connected to the desktop it hears from the remote desktop agent's helper in
//! the same logon session, which it can also ask to end that. It has no key,
//! and no connection to anything else.

#![cfg_attr(windows, windows_subsystem = "windows")]

mod icon;
mod menu;
mod session;

#[cfg(not(target_os = "linux"))]
#[path = "native.rs"]
mod tray;
#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod tray;

use std::{
    io,
    process::{Command, ExitCode, Stdio},
    thread,
};

use wire::{SessionStatus, TrayNews, TrayState, pipe};

/// What happens to a tray.
#[derive(Debug, Clone)]
enum News {
    State(Box<TrayState>),
    /// Somebody is connected, or no longer.
    Session(Option<SessionStatus>),
    /// An entry of the menu was chosen.
    Chosen(menu::Choice),
    /// Nobody is there any more to say what to show.
    End,
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let done = match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => tray::run(),
        #[cfg(target_os = "linux")]
        ["all"] => trays::relay().map_err(|e| e.to_string()),
        ["--version"] => {
            println!("outpost-tray {}", release::LONG_VERSION);
            Ok(())
        }
        _ => Err("outpost-agent starts this program.".into()),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("outpost-tray: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Passes on what outpost-agent says, until it says no more.
fn listen(tell: impl Fn(News) + Send + 'static) {
    thread::spawn(move || {
        while let Ok(state) = pipe::read::<TrayState>(&mut io::stdin()) {
            tell(News::State(Box::new(state)));
        }
        tell(News::End);
    });
}

/// Tells outpost-agent whether the icon is there, if that is news.
#[derive(Default)]
struct Shown(Option<TrayNews>);

impl Shown {
    /// `None`: it is there.
    fn tell(&mut self, problem: Option<&str>) {
        let news = TrayNews {
            is_shown: problem.is_none(),
            problem: problem.unwrap_or_default().into(),
        };
        if self.0.as_ref() != Some(&news) {
            let _ = pipe::write(&mut io::stdout(), &news);
            self.0 = Some(news);
        }
    }
}

/// Opens an address in the person's browser.
fn open(address: &str) {
    // The policy allows nothing else, and what is opened here never comes from
    // anywhere else either.
    if !address.starts_with("https://") {
        return;
    }
    let mut opener = if cfg!(windows) {
        // The system's own, wherever this runs.
        let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let mut opener = Command::new(format!(r"{system}\System32\rundll32.exe"));
        opener.arg("url.dll,FileProtocolHandler");
        opener
    } else if cfg!(target_os = "macos") {
        Command::new("/usr/bin/open")
    } else {
        Command::new("xdg-open")
    };
    opener
        .arg(address)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Ok(mut opener) = opener.spawn() {
        // Somebody has to take note of its end.
        thread::spawn(move || opener.wait());
    }
}
