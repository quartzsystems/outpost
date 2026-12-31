// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Where the viewer lives on a computer, and how links find it: put there by
//! an installer, or by itself, in a directory of the user's own and without an
//! administrator. A newer one takes its place there.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

use std::path::{Path, PathBuf};
#[cfg(not(target_os = "macos"))]
use std::{fs, io, process::Command};

use winit::window::{Icon, Window, WindowAttributes};

#[cfg(target_os = "linux")]
use linux as system;
#[cfg(target_os = "macos")]
use macos as system;
#[cfg(target_os = "macos")]
pub use macos::{has_opened, open_links};
#[cfg(windows)]
use windows as system;

/// The logo.
fn icon() -> Option<Icon> {
    #[cfg(windows)]
    {
        use winit::platform::windows::IconExtWindows;
        Icon::from_resource(1, None).ok()
    }
    #[cfg(target_os = "linux")]
    {
        linux::icon()
    }
    // It is the bundle's.
    #[cfg(target_os = "macos")]
    None
}

/// What all windows of the viewer have in common.
pub fn window(title: impl Into<String>) -> WindowAttributes {
    let attributes = Window::default_attributes()
        .with_title(title)
        .with_window_icon(icon());
    #[cfg(target_os = "linux")]
    let attributes = {
        use winit::platform::{wayland::WindowAttributesExtWayland, x11::WindowAttributesExtX11};
        // Both are how a desktop knows whose windows these are.
        let attributes = WindowAttributesExtWayland::with_name(attributes, linux::NAME, "");
        WindowAttributesExtX11::with_name(attributes, linux::NAME, linux::NAME)
    };
    attributes
}

/// Where a newer viewer is to be fetched by hand, if this one was installed by
/// something else that also replaces it: a part of the server's address.
pub fn by_hand() -> Option<&'static str> {
    #[cfg(target_os = "linux")]
    if std::env::current_exe().is_ok_and(|program| linux::is_packaged(&program)) {
        return Some(linux::package());
    }
    #[cfg(target_os = "macos")]
    if let Ok(program) = std::env::current_exe() {
        return macos::by_hand(&program);
    }
    None
}

/// The newer viewer the server has, verified as agents verify theirs, in the
/// place of this one. The old one goes on running until it ends.
pub fn update(server_url: &str) -> Result<(), String> {
    let program = std::env::current_exe().map_err(|e| e.to_string())?;
    let system = signing::manifest::System::current().ok_or("there is none for this system")?;
    if let Some(package) = by_hand() {
        return Err(format!(
            "it was installed by somebody else. The newer one is at {server_url}{package}"
        ));
    }
    let version = release::VERSION
        .parse()
        .map_err(|_| "this viewer has no version".to_owned())?;
    let updater = update::Updater {
        program: if cfg!(target_os = "macos") {
            "outpost-viewer-dmg"
        } else {
            "outpost-viewer"
        },
        system,
        version,
        key: update::built_in_key(),
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    #[cfg(target_os = "macos")]
    let staged = std::env::temp_dir().join(format!("outpost-viewer-{}.dmg", std::process::id()));
    #[cfg(not(target_os = "macos"))]
    let staged = update::staged(&program);
    runtime
        .block_on(updater.fetch(server_url, &staged))
        .map_err(|e| e.to_string())?;
    #[cfg(target_os = "macos")]
    let put = {
        let put = macos::install(&program, &staged);
        let _ = std::fs::remove_file(staged);
        put
    };
    #[cfg(not(target_os = "macos"))]
    let put = update::swap(&program);
    put.map_err(|e| format!("putting it in place: {e}"))
}

/// What is left of the version before this one.
pub fn tidy(program: &Path) {
    #[cfg(target_os = "macos")]
    macos::tidy(program);
    // It may still be running: next time, then.
    #[cfg(not(target_os = "macos"))]
    {
        let _ = fs::remove_file(update::kept(program));
        let _ = fs::remove_file(update::staged(program));
    }
}

/// What became of getting ready.
pub struct Ready {
    pub place: PathBuf,
    /// It is not where it was started from.
    pub moved: bool,
}

/// Where the viewer keeps what it has to remember for itself.
pub fn state() -> PathBuf {
    system::state()
}

/// Puts the viewer where it stays, unless it is there, and has the system open
/// links with it.
pub fn settle() -> Result<Ready, String> {
    system::settle(&std::env::current_exe().map_err(|e| e.to_string())?)
}

#[cfg(not(target_os = "macos"))]
fn same(a: &Path, b: &Path) -> bool {
    matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

/// Whether what is there says that it is newer than this.
#[cfg(not(target_os = "macos"))]
fn newer_there(place: &Path) -> bool {
    let mut command = Command::new(place);
    command.arg("--version");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(NO_WINDOW);
    }
    let version = |text: &str| text.trim().parse::<signing::manifest::Version>().ok();
    let there = command
        .output()
        .ok()
        .and_then(|o| version(&String::from_utf8_lossy(&o.stdout)));
    there > version(release::VERSION)
}

#[cfg(not(target_os = "macos"))]
fn put(program: &Path, place: &Path) -> io::Result<()> {
    if let Some(directory) = place.parent() {
        fs::create_dir_all(directory)?;
    }
    let staged = update::staged(place);
    fs::copy(program, &staged)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&staged, fs::Permissions::from_mode(0o755))?;
    }
    if place.exists() {
        // It may be running.
        update::swap(place)
    } else {
        fs::rename(staged, place)
    }
}
