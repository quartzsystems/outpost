// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! On Linux a package puts the viewer in its place and tells the desktop what
//! opens links. The one that was downloaded as a single file does both itself,
//! for this user.

use std::{
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use winit::window::Icon;

use super::{Ready, newer_there, put, same};

/// Its name for the desktop, which also names its windows.
pub const NAME: &str = "outpost-viewer";
const ENTRY: &str = include_str!("../../../../packaging/viewer/outpost-viewer.desktop");
const ICON: &str = include_str!("../../../../web/app/src/assets/outpost-mark-color.svg");
const PICTURES: &[u8] = include_bytes!("../../../../web/app/public/favicon.ico");
/// How each of them begins.
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
const LINKS: &str = "x-scheme-handler/outpost";

/// The logo as those have it that do not look for the entry: the largest of the
/// pictures in the icon.
pub fn icon() -> Option<Icon> {
    let last = PICTURES.windows(8).rposition(|at| at == PNG)?;
    let mut read = png::Decoder::new(io::Cursor::new(&PICTURES[last..]))
        .read_info()
        .ok()?;
    let mut rgba = vec![0; read.output_buffer_size()?];
    let info = read.next_frame(&mut rgba).ok()?;
    Icon::from_rgba(rgba, info.width, info.height).ok()
}

/// The user's own directory of this kind, as desktops agree on them.
fn directory(variable: &str, otherwise: &str) -> PathBuf {
    let set = std::env::var_os(variable).map(PathBuf::from);
    set.filter(|path| path.is_absolute()).unwrap_or_else(|| {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        home.unwrap_or_else(std::env::temp_dir).join(otherwise)
    })
}

fn data() -> PathBuf {
    directory("XDG_DATA_HOME", ".local/share")
}

pub fn state() -> PathBuf {
    data().join("outpost")
}

/// Whether a package has put it there, which then also replaces it.
pub fn is_packaged(program: &Path) -> bool {
    program.starts_with("/usr") || program.starts_with("/opt")
}

/// Which package this computer takes, by its address on a server.
pub fn package() -> &'static str {
    if Path::new("/etc/debian_version").exists() {
        "/download/viewer/linux.deb"
    } else {
        "/download/viewer/linux.rpm"
    }
}

/// Puts the viewer where it stays and has the desktop open links with it. What
/// is there already stays if it is newer.
pub fn settle(program: &Path) -> Result<Ready, String> {
    if is_packaged(program) {
        return Ok(Ready {
            place: program.into(),
            moved: false,
        });
    }
    let place = state().join(NAME);
    let moved = !same(program, &place);
    if moved && !newer_there(&place) {
        put(program, &place).map_err(|e| format!("It cannot be stored: {e}."))?;
    }
    register(&place).map_err(|e| format!("The desktop does not take it: {e}."))?;
    Ok(Ready { place, moved })
}

fn register(place: &Path) -> io::Result<()> {
    let applications = data().join("applications");
    let icons = data().join("icons/hicolor/scalable/apps");
    fs::create_dir_all(&applications)?;
    fs::create_dir_all(&icons)?;
    fs::write(icons.join(format!("{NAME}.svg")), ICON)?;
    let entry = format!("{NAME}.desktop");
    fs::write(applications.join(&entry), entry_for(place))?;
    let settings = directory("XDG_CONFIG_HOME", ".config");
    fs::create_dir_all(&settings)?;
    let list = settings.join("mimeapps.list");
    let before = match fs::read_to_string(&list) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        read => read?,
    };
    let after = with_default(&before, LINKS, &entry);
    if after != before {
        let new = settings.join("mimeapps.list.outpost");
        fs::write(&new, after)?;
        fs::rename(new, list)?;
    }
    // Some desktops look only here, and not all have it.
    let _ = Command::new("update-desktop-database")
        .arg(applications)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    Ok(())
}

/// The desktop entry, for a viewer that is elsewhere than a package has it.
fn entry_for(place: &Path) -> String {
    let mut quoted = String::from("\"");
    for c in place.to_string_lossy().chars() {
        match c {
            '"' | '`' | '$' => quoted.extend(['\\', '\\', c]),
            '\\' => quoted.push_str("\\\\\\\\"),
            '%' => quoted.push_str("%%"),
            _ => quoted.push(c),
        }
    }
    quoted.push('"');
    ENTRY.replace(&format!("Exec={NAME} "), &format!("Exec={quoted} "))
}

/// The list of what opens what, with this one in it; the rest stays as it is.
fn with_default(list: &str, what: &str, opens: &str) -> String {
    const SECTION: &str = "[Default Applications]";
    let line = format!("{what}={opens};");
    let mut out: Vec<&str> = Vec::new();
    let (mut inside, mut done) = (false, false);
    for old in list.lines() {
        let begins = old.trim_start().starts_with('[');
        if begins {
            inside = old.trim() == SECTION;
        }
        let names = old.split_once('=').map(|(name, _)| name.trim());
        if inside && names == Some(what) {
            continue;
        }
        out.push(old);
        if begins && inside && !done {
            out.push(&line);
            done = true;
        }
    }
    if !done {
        if out.last().is_some_and(|last| !last.is_empty()) {
            out.push("");
        }
        out.extend([SECTION, &line]);
    }
    out.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_opened_with_it_and_the_rest_stays() {
        let ours = "x-scheme-handler/outpost=outpost-viewer.desktop;";
        assert_eq!(
            with_default("", LINKS, "outpost-viewer.desktop"),
            format!("[Default Applications]\n{ours}\n")
        );
        let before = "[Added Associations]\nx-scheme-handler/outpost=a;\n\n[Default Applications]\n\
                      text/html=firefox.desktop\nx-scheme-handler/outpost = other.desktop\n";
        let after = with_default(before, LINKS, "outpost-viewer.desktop");
        assert_eq!(
            after,
            format!(
                "[Added Associations]\nx-scheme-handler/outpost=a;\n\n[Default Applications]\n\
                 {ours}\ntext/html=firefox.desktop\n"
            )
        );
        assert_eq!(with_default(&after, LINKS, "outpost-viewer.desktop"), after);
    }

    #[test]
    fn windows_have_the_logo() {
        assert!(icon().is_some());
    }

    #[test]
    fn the_entry_starts_the_viewer_wherever_it_is() {
        let entry = entry_for(Path::new("/home/ada b/50%/outpost-viewer"));
        assert!(
            entry.contains("\nExec=\"/home/ada b/50%%/outpost-viewer\" --link %u\n"),
            "{entry}"
        );
        assert!(is_packaged(Path::new("/usr/bin/outpost-viewer")));
        assert!(!is_packaged(Path::new(
            "/home/ada/Downloads/outpost-viewer"
        )));
    }
}
