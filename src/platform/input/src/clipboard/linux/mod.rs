// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The clipboard on Linux: an X server's, or a Wayland desktop's, which a program
//! has through its windows or, without any, through the portal.

mod portal;
mod wayland;
mod x11;

use std::{ffi::OsString, os::unix::ffi::OsStringExt, path::PathBuf};

pub use portal::{Now, open as open_portal};
use raw_window_handle::RawDisplayHandle;
pub use x11::open;

use super::{Clipboard, Copied, Display, Fell, Hear, MOST, MOST_PICTURE};
use crate::Error;

const TEXTS: [&str; 5] = [
    "text/plain;charset=utf-8",
    "UTF8_STRING",
    "text/plain",
    "TEXT",
    "STRING",
];
const PNG: &str = "image/png";
/// Password managers say so that nobody is to keep it.
const SECRET: &str = "x-kde-passwordManagerHint";

fn text(data: Vec<u8>) -> Option<Copied> {
    if data.len() > MOST {
        return Some(Copied::TooLarge);
    }
    let text = String::from_utf8(data).ok()?;
    (!text.is_empty()).then_some(Copied::Text(text))
}

/// A PNG that was copied.
fn picture(data: Vec<u8>) -> Option<Copied> {
    if data.len() > MOST_PICTURE {
        return Some(Copied::PictureTooLarge);
    }
    (!data.is_empty()).then_some(Copied::Picture(data))
}

/// The one of the desktop that these windows are on.
pub fn open_for(display: Display, hear: Hear, fell: Fell) -> Result<Box<dyn Clipboard>, Error> {
    let handle = display.display_handle();
    match handle.map(|h| h.as_raw()) {
        Ok(RawDisplayHandle::Wayland(_)) => wayland::open(display, hear, fell),
        _ => open(hear),
    }
}

/// The files of this computer in a list of addresses, as file managers give
/// them.
pub fn files(list: &[u8]) -> Vec<PathBuf> {
    let lines = list.split(|b| *b == b'\n');
    lines.filter_map(|line| file(line.trim_ascii())).collect()
}

fn file(address: &[u8]) -> Option<PathBuf> {
    let after = address.strip_prefix(b"file://")?;
    // The computer's name, or nothing.
    let path = &after[after.iter().position(|b| *b == b'/')?..];
    let host = &after[..after.len() - path.len()];
    if !host.is_empty() && host != b"localhost" {
        return None;
    }
    let mut out = Vec::with_capacity(path.len());
    let mut rest = path;
    while let Some((first, more)) = rest.split_first() {
        let code = |hex: &[u8]| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok();
        match more.get(..2).filter(|_| *first == b'%').and_then(code) {
            Some(byte) => {
                out.push(byte);
                rest = &more[2..];
            }
            None => {
                out.push(*first);
                rest = more;
            }
        }
    }
    Some(PathBuf::from(OsString::from_vec(out)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_files_again() {
        let list = b"# copied\r\nfile:///home/ada/a%20b%25.txt\r\nfile://localhost/tmp/x\r\n\
            https://example.com/y\r\nfile://elsewhere/z\r\nfile:///tmp/100%\r\n";
        assert_eq!(
            files(list),
            ["/home/ada/a b%.txt", "/tmp/x", "/tmp/100%"].map(PathBuf::from)
        );
        assert!(files(b"").is_empty());
    }
}
