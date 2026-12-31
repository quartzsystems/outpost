// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What launchd keeps running in each desktop of a Mac: it says what can be
//! done there, starts the helpers, and asks whoever is there for what only they
//! can allow. It ends with its connection, and launchd starts it again: after an
//! update it is the new one then.

use std::{
    fs, io,
    io::Write as _,
    path::Path,
    process::{Command, ExitCode, Stdio},
    thread,
    time::{Duration, Instant},
};

use service::desktops;
use wire::{
    Message as _, RemoteDesktop,
    remote_desktop::{Permission, State},
};

use super::{door, screen};
use crate::{kit::listed, pipe};

/// How often it is looked while something is still to be allowed.
const LOOK_EVERY: Duration = Duration::from_secs(5);
/// And otherwise: it may be taken back.
const LOOK_RARELY: Duration = Duration::from_secs(60);
/// Saying what a helper could do takes no longer than this.
const SAY_LIMIT: Duration = Duration::from_secs(20);
/// Somebody who opened System Settings has so long before the next question.
const ALLOW_LIMIT: Duration = Duration::from_secs(300);
/// Whoever chose Later is not asked again for so long, or until the Mac
/// restarts.
const LATER: Duration = Duration::from_secs(24 * 60 * 60);

const TITLE: &str = "Outpost needs your permission";

/// What each is for, and where in System Settings it is.
fn about(permission: Permission) -> (&'static str, &'static str) {
    match permission {
        Permission::Accessibility => (
            "Accessibility lets your support use this Mac's mouse and keyboard while they help \
             you. Without it they can only look.",
            "Privacy_Accessibility",
        ),
        _ => (
            "Screen Recording lets your support see this Mac's screen while they help you. \
             Without it they see nothing.",
            "Privacy_ScreenCapture",
        ),
    }
}

fn name(permission: Permission) -> &'static str {
    match permission {
        Permission::Accessibility => "Accessibility",
        _ => "Screen Recording",
    }
}

/// `helper abilities`: what can be done here, as this process may.
pub fn say() -> ExitCode {
    // One that hangs would keep whoever asks waiting.
    thread::spawn(|| {
        thread::sleep(SAY_LIMIT);
        std::process::exit(1);
    });
    let said = here().encode_to_vec();
    match io::stdout().write_all(&said) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

fn here() -> RemoteDesktop {
    let may = [
        (Permission::ScreenRecording, capture::may_see()),
        (Permission::Accessibility, input::may_act()),
    ];
    let missing = may.iter().filter(|(_, may)| !may);
    let missing: Vec<i32> = missing.map(|(p, _)| (*p).into()).collect();
    let state = if !may[0].1 {
        State::NeedsPermission
    } else if capture::displays().is_ok_and(|d| d.is_empty()) {
        State::NoDesktop
    } else {
        State::Ready
    };
    RemoteDesktop {
        state: state.into(),
        missing,
        abilities: listed(&*screen::kit()),
        ..RemoteDesktop::default()
    }
}

/// Asks a new process of ours: this one is told what was allowed when it began.
fn look() -> io::Result<RemoteDesktop> {
    let said = Command::new(std::env::current_exe()?)
        .args(["helper", "abilities"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()?;
    if !said.status.success() {
        return Err(io::Error::other("it cannot be told what can be done here"));
    }
    RemoteDesktop::decode(&said.stdout[..]).map_err(io::Error::other)
}

fn missing(said: &RemoteDesktop) -> Vec<Permission> {
    let all = said.missing.iter();
    all.filter_map(|p| Permission::try_from(*p).ok()).collect()
}

fn start(numbers: [u64; 3]) -> io::Result<()> {
    let mut helper = Command::new(std::env::current_exe()?)
        .arg("helper")
        .args(numbers.map(|n| n.to_string()))
        .stdin(Stdio::null())
        .spawn()?;
    thread::spawn(move || helper.wait());
    Ok(())
}

/// Asks for one after the other, with a window that says what it is for and
/// opens its place in System Settings.
fn ask() {
    // It is this account's own, and gone with the next start.
    let asked = std::env::temp_dir().join("systems.quartz.outpost.asked");
    let ago = fs::metadata(&asked).and_then(|m| m.modified()).ok();
    if ago.is_some_and(|at| at.elapsed().is_ok_and(|ago| ago < LATER)) {
        return;
    }
    let mut left = look().map(|said| missing(&said)).unwrap_or_default();
    while let Some(permission) = left.first().copied() {
        let all: Vec<_> = left.iter().map(|p| name(*p)).collect();
        let (why, place) = about(permission);
        let more = format!(
            "Outpost, which your support uses to help you with this Mac, still needs {}.\n\n{why}\
             \n\nIn System Settings, under Privacy & Security, {}, switch on \
             outpost-remote-agent. An administrator's password may be needed.",
            all.join(" and "),
            name(permission),
        );
        if capture::ask(TITLE, &more, &["Open System Settings", "Later"]) != 0 {
            let _ = fs::write(&asked, "");
            return;
        }
        // It puts this program into that list.
        match permission {
            Permission::Accessibility => input::ask_to_act(),
            _ => capture::ask_to_see(),
        };
        let page = format!("x-apple.systempreferences:com.apple.preference.security?{place}");
        let _ = Command::new("/usr/bin/open").arg(page).status();
        let since = Instant::now();
        while left.contains(&permission) {
            if since.elapsed() > ALLOW_LIMIT {
                let _ = fs::write(&asked, "");
                return;
            }
            thread::sleep(LOOK_EVERY);
            if let Ok(said) = look() {
                left = missing(&said);
            }
        }
    }
}

/// `helper wait`: for as long as the service is there. Needs `capture::run_app`.
pub fn wait() -> i32 {
    match serve() {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("the service is gone: {error}");
            1
        }
    }
}

fn serve() -> io::Result<()> {
    let mut service = door::wait(Path::new(desktops::SOCKET))?;
    let mut orders = service.try_clone()?;
    thread::spawn(move || {
        while let Ok(numbers) = door::wanted(&mut orders) {
            if let Err(error) = start(numbers) {
                eprintln!("no helper can be started: {error}");
            }
        }
        // The service is gone.
        std::process::exit(0);
    });
    let mut said = None;
    let mut is_asked = false;
    loop {
        let now = look()?;
        let is_missing = !now.missing.is_empty();
        if said.as_ref() != Some(&now) {
            pipe::write(&mut service, &now)?;
            said = Some(now);
        }
        // Nobody is there to allow it at the login window, which is root's.
        if is_missing && !is_asked && std::env::var_os("USER").is_some_and(|u| u != "root") {
            is_asked = true;
            thread::spawn(ask);
        }
        thread::sleep(if is_missing { LOOK_EVERY } else { LOOK_RARELY });
    }
}
