// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! On Windows the viewer is one file, which puts itself where it stays.

use std::path::{Path, PathBuf};

use super::{Ready, newer_there, put, same};

pub fn state() -> PathBuf {
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    local.unwrap_or_else(std::env::temp_dir).join("Outpost")
}

/// Puts the viewer where it stays and has Windows open links with it, for
/// this user. What is there already stays if it is newer.
pub fn settle(program: &Path) -> Result<Ready, String> {
    let local = std::env::var_os("LOCALAPPDATA").ok_or("Windows does not say where to.")?;
    let place = Path::new(&local).join("Outpost").join("outpost-viewer.exe");
    if !same(program, &place) && !newer_there(&place) {
        put(program, &place).map_err(|e| format!("It cannot be stored: {e}."))?;
    }
    register(&place).map_err(|e| format!("Windows does not take it: {e}."))?;
    Ok(Ready { place, moved: true })
}

/// For this user only, which needs nobody's permission.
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
