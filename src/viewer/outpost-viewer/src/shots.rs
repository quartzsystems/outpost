// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Screenshots that were asked for, and where they go.

use std::{
    fs::File,
    io::Write,
    path::{Path, PathBuf},
};

use time::OffsetDateTime;
use wire::remote::ScreenshotWanted;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum To {
    Clipboard,
    /// Into this folder.
    Folder(PathBuf),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShotWish {
    /// Of this monitor.
    Of(u32),
    ToFile,
    ToClipboard,
    /// Into another folder from now on.
    ChooseFolder,
}

/// One that is on its way.
struct Waiting {
    wanted: ScreenshotWanted,
    to: To,
}

#[derive(Default)]
pub struct State {
    /// The monitor that was chosen.
    pub display: Option<u32>,
    /// Where they are saved, once somebody has said so.
    pub folder: Option<PathBuf>,
    waiting: Vec<Waiting>,
    count: u32,
}

impl State {
    pub fn into(folder: Option<PathBuf>) -> Self {
        Self {
            folder,
            ..Self::default()
        }
    }

    pub fn is_waiting(&self) -> bool {
        !self.waiting.is_empty()
    }

    /// What the device is to be asked.
    pub fn wants(&mut self, display: u32, to: To) -> ScreenshotWanted {
        self.count += 1;
        let number = self.count;
        let wanted = ScreenshotWanted { display, number };
        self.waiting.push(Waiting { wanted, to });
        wanted
    }

    /// The same again, of a device that has come back.
    pub fn again(&self) -> Vec<ScreenshotWanted> {
        self.waiting.iter().map(|w| w.wanted).collect()
    }

    /// This one has come: its monitor, and where it goes. `None` if nobody
    /// waits for it.
    pub fn came(&mut self, number: u32) -> Option<(u32, To)> {
        let is = |w: &Waiting| w.wanted.number == number;
        let i = self.waiting.iter().position(is)?;
        let waited = self.waiting.remove(i);
        Some((waited.wanted.display, waited.to))
    }

    /// Nothing that waits comes any more.
    pub fn over(&mut self) {
        self.waiting.clear();
    }
}

/// What a file of this name may be called on Windows.
pub fn fits(name: &str) -> String {
    let odd = |c: char| c.is_control() || r#"<>:"/\|?*"#.contains(c);
    let name = name.replace(odd, "-");
    name.trim_matches([' ', '.']).chars().take(100).collect()
}

/// Writes it beside those that are there, named after what it shows and when.
pub fn save(
    folder: &Path,
    device: &str,
    monitor: usize,
    at: OffsetDateTime,
    png: &[u8],
) -> std::io::Result<PathBuf> {
    let name = format!(
        "{} – Monitor {monitor} – {} {:02}.{:02}.{:02}",
        fits(device),
        at.date(),
        at.hour(),
        at.minute(),
        at.second()
    );
    let mut count = 1;
    loop {
        let more = if count == 1 {
            String::new()
        } else {
            format!(" ({count})")
        };
        let path = folder.join(format!("{name}{more}.png"));
        match File::create_new(&path) {
            Ok(mut file) => {
                let written = file.write_all(png);
                drop(file);
                if written.is_err() {
                    let _ = std::fs::remove_file(&path);
                }
                return written.map(|()| path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && count < 1000 => count += 1,
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn each_goes_where_it_was_wanted_once() {
        let mut state = State::default();
        let one = state.wants(7, To::Clipboard);
        let two = state.wants(8, To::Folder("here".into()));
        assert_eq!(state.again(), [one, two]);
        assert_eq!(state.came(two.number), Some((8, To::Folder("here".into()))));
        assert_eq!(state.came(two.number), None);
        assert!(state.is_waiting());
        state.over();
        assert!(!state.is_waiting());
        assert_eq!(state.came(one.number), None);
    }

    #[test]
    fn files_are_never_replaced() {
        let folder = std::env::temp_dir().join(format!("outpost-shots-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let at = OffsetDateTime::UNIX_EPOCH;
        let one = save(&folder, "Desk: 1/2", 1, at, b"one").unwrap();
        let two = save(&folder, "Desk: 1/2", 1, at, b"two").unwrap();
        let name = one.file_name().unwrap().to_str().unwrap();
        assert_eq!(name, "Desk- 1-2 – Monitor 1 – 1970-01-01 00.00.00.png");
        assert_eq!(std::fs::read(&one).unwrap(), b"one");
        assert_eq!(std::fs::read(&two).unwrap(), b"two");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
