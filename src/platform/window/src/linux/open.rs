// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Having the desktop show something in another program.

use std::{
    io,
    path::Path,
    process::{Command, Stdio},
};

/// Shows a file or a folder in its own folder.
pub fn reveal(path: &str) -> io::Result<()> {
    if shows(path).is_ok() {
        return Ok(());
    }
    // This file manager only opens folders.
    let folder = Path::new(path).parent().unwrap_or(Path::new("/"));
    open_address(&folder.to_string_lossy())
}

fn shows(path: &str) -> Result<(), portal::Error> {
    const FILES: &str = "org.freedesktop.FileManager1";
    let files = portal::Part::of(FILES, "/org/freedesktop/FileManager1", FILES)?;
    files.call("ShowItems", &(vec![address(path)], ""))
}

/// A path as an address.
fn address(path: &str) -> String {
    let mut out = String::from("file://");
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"/-_.~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Opens an address in the web browser, or a folder in the file manager.
pub fn open_address(address: &str) -> io::Result<()> {
    let mut opener = Command::new("xdg-open");
    opener.arg(address).stdin(Stdio::null());
    let mut opener = opener.spawn()?;
    // Somebody has to take note of its end.
    std::thread::spawn(move || opener.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_addresses() {
        assert_eq!(
            address("/home/ada/a b%.txt"),
            "file:///home/ada/a%20b%25.txt"
        );
    }
}
