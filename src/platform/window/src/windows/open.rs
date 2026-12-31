// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Having Windows show something in another program.

use std::{io, os::windows::process::CommandExt, process::Command};

/// Shows a file or a folder in its own folder.
pub fn reveal(path: &str) -> io::Result<()> {
    // A path has no quotation marks in it.
    Command::new("explorer.exe")
        .raw_arg(format!("/select,\"{path}\""))
        .spawn()
        .map(drop)
}

/// Opens an address in the web browser.
pub fn open_address(address: &str) -> io::Result<()> {
    Command::new("rundll32.exe")
        .args(["url.dll,FileProtocolHandler", address])
        .spawn()
        .map(drop)
}
