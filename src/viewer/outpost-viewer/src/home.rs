// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Where the viewer lives on a computer, and how links find it: in a
//! directory of the user's own, without an installer or an administrator. A
//! newer one takes its place there.

use std::path::{Path, PathBuf};

#[cfg(windows)]
use std::{fs, io, process::Command};

use winit::window::Icon;

/// The logo, from the program itself.
pub fn icon() -> Option<Icon> {
    #[cfg(windows)]
    {
        use winit::platform::windows::IconExtWindows;
        Icon::from_resource(1, None).ok()
    }
    #[cfg(not(windows))]
    None
}

/// The newer viewer the server has, verified as agents verify theirs, in the
/// place of this one. The old one goes on running until it ends.
pub fn update(server_url: &str) -> Result<(), String> {
    let program = std::env::current_exe().map_err(|e| e.to_string())?;
    let version = release::VERSION
        .parse()
        .map_err(|_| "this viewer has no version".to_owned())?;
    let updater = update::Updater {
        program: "outpost-viewer",
        system: signing::manifest::System::Windows,
        version,
        key: update::built_in_key(),
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let staged = update::staged(&program);
    runtime
        .block_on(updater.fetch(server_url, &staged))
        .map_err(|e| e.to_string())?;
    update::swap(&program).map_err(|e| format!("putting it in place: {e}"))
}

/// What is left of the version before this one.
pub fn tidy(program: &Path) {
    // It may still be running: next time, then.
    let _ = std::fs::remove_file(update::kept(program));
    let _ = std::fs::remove_file(update::staged(program));
}

/// What became of getting ready.
pub struct Ready {
    pub place: PathBuf,
}

/// Where the viewer keeps what it has to remember for itself.
pub fn state() -> PathBuf {
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    local.unwrap_or_else(std::env::temp_dir).join("Outpost")
}

#[cfg(not(windows))]
pub fn settle() -> Result<Ready, String> {
    Err("On this system the viewer only runs with --headless for now.".into())
}

/// Puts the viewer where it stays and has Windows open links with it, for
/// this user. What is there already stays if it is newer.
#[cfg(windows)]
pub fn settle() -> Result<Ready, String> {
    let program = std::env::current_exe().map_err(|e| e.to_string())?;
    let local = std::env::var_os("LOCALAPPDATA").ok_or("Windows does not say where to.")?;
    let place = Path::new(&local).join("Outpost").join("outpost-viewer.exe");
    if !same(&program, &place) && !newer_there(&place) {
        put(&program, &place).map_err(|e| format!("It cannot be stored: {e}."))?;
    }
    register(&place).map_err(|e| format!("Windows does not take it: {e}."))?;
    Ok(Ready { place })
}

#[cfg(windows)]
fn same(a: &Path, b: &Path) -> bool {
    matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

/// Whether what is there says that it is newer than this.
#[cfg(windows)]
fn newer_there(place: &Path) -> bool {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    let said = Command::new(place)
        .arg("--version")
        .creation_flags(NO_WINDOW)
        .output();
    let version = |text: &str| text.trim().parse::<signing::manifest::Version>().ok();
    let there = said
        .ok()
        .and_then(|o| version(&String::from_utf8_lossy(&o.stdout)));
    there > version(release::VERSION)
}

#[cfg(windows)]
fn put(program: &Path, place: &Path) -> io::Result<()> {
    if let Some(directory) = place.parent() {
        fs::create_dir_all(directory)?;
    }
    let staged = update::staged(place);
    fs::copy(program, &staged)?;
    if place.exists() {
        // It may be running.
        update::swap(place)
    } else {
        fs::rename(staged, place)
    }
}

/// For this user only, which needs nobody's permission.
#[cfg(windows)]
fn register(place: &Path) -> windows_registry::Result<()> {
    let user = windows_registry::CURRENT_USER;
    let scheme = user.create("Software\\Classes\\outpost")?;
    scheme.set_string("", "URL:Outpost")?;
    scheme.set_string("URL Protocol", "")?;
    let place = place.display();
    let icon = user.create("Software\\Classes\\outpost\\DefaultIcon")?;
    icon.set_string("", format!("\"{place}\",0"))?;
    let command = user.create("Software\\Classes\\outpost\\shell\\open\\command")?;
    // What comes after --link is a link or nothing; see args.
    command.set_string("", format!("\"{place}\" --link \"%1\""))
}
