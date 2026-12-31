// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Having macOS show something in another program.

use std::{io, process::Command};

fn run(args: &[&str]) -> io::Result<()> {
    let mut opener = Command::new("/usr/bin/open").args(args).spawn()?;
    // Somebody has to take note of its end.
    std::thread::spawn(move || opener.wait());
    Ok(())
}

/// Shows a file or a folder in its own folder.
pub fn reveal(path: &str) -> io::Result<()> {
    run(&["-R", path])
}

/// Opens an address in the web browser, or a folder in the Finder.
pub fn open_address(address: &str) -> io::Result<()> {
    // Never an option, whatever it says.
    run(&["--", address])
}
