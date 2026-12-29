// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Which of the device's monitors are shown where: in the first window, or in
//! windows of their own. And where those were the last time.

use wire::remote::Display;

use crate::pane::{Shows, shown_in};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    /// What the first window shows.
    pub shows: Shows,
    /// The displays that have a window of their own.
    pub popped: Vec<u32>,
}

impl Default for Choice {
    fn default() -> Self {
        Self {
            shows: Shows::All,
            popped: Vec::new(),
        }
    }
}

impl Choice {
    /// What the device is to send: all there is, or just these.
    pub fn wanted(&self, displays: &[Display]) -> (bool, Vec<u32>) {
        if self.shows == Shows::All {
            // Those that have their own window are shown there.
            return (true, Vec::new());
        }
        let here = shown_in(self.shows, displays, &self.popped);
        let all = here.iter().map(|d| d.id).chain(self.popped.iter().copied());
        (false, all.collect())
    }

    /// Gives a display its own window; `false` if it has one.
    pub fn pop_out(&mut self, display: u32) -> bool {
        if self.popped.contains(&display) {
            return false;
        }
        self.popped.push(display);
        if self.shows == Shows::One(display) {
            self.shows = Shows::All;
        }
        true
    }

    pub fn put_back(&mut self, display: u32) {
        self.popped.retain(|d| *d != display);
    }

    /// The device has these displays now; those whose windows have nothing
    /// left to show.
    pub fn follow(&mut self, displays: &[Display]) -> Vec<u32> {
        let is_there = |id: u32| displays.iter().any(|d| d.id == id);
        if matches!(self.shows, Shows::One(id) if !is_there(id)) {
            self.shows = Shows::All;
        }
        self.popped.extract_if(.., |d| !is_there(*d)).collect()
    }
}

/// Where a window is on this computer, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spot {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Spot {
    fn write(self) -> String {
        format!("{} {} {} {}", self.x, self.y, self.width, self.height)
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    fn read(text: &str) -> Option<Self> {
        let mut parts = text.split(' ');
        let spot = Self {
            x: parts.next()?.parse().ok()?,
            y: parts.next()?.parse().ok()?,
            width: parts.next()?.parse().ok()?,
            height: parts.next()?.parse().ok()?,
        };
        parts.next().is_none().then_some(spot)
    }

    /// Whether enough of its title can be reached on a screen that begins
    /// there and is so large: the screens may be others by now.
    pub fn is_on(self, (x, y): (i32, i32), (width, height): (u32, u32)) -> bool {
        let middle = self.x.saturating_add_unsigned(self.width / 2);
        (x..x.saturating_add_unsigned(width)).contains(&middle)
            && (y..y.saturating_add_unsigned(height)).contains(&self.y.saturating_add(8))
    }
}

/// What holds for every device.
#[cfg(windows)]
const SETTINGS: &str = "Software\\Outpost\\Viewer";
#[cfg(windows)]
const SCREENSHOTS: &str = "Screenshots";

/// Its name among them; displays have numbers.
#[cfg(windows)]
const FOLDER: &str = "Folder";

/// What this user's settings say about each device: which of its monitors had
/// a window of their own, and where.
pub struct Memory {
    device: String,
}

impl Memory {
    /// `None` for an id that is none: it becomes part of a path.
    pub fn of(device: &str) -> Option<Self> {
        let fits = |c: char| c.is_ascii_alphanumeric() || c == '-';
        (!device.is_empty() && device.len() <= 64 && device.chars().all(fits)).then(|| Self {
            device: device.into(),
        })
    }
}

#[cfg(windows)]
impl Memory {
    fn key(&self) -> windows_registry::Result<windows_registry::Key> {
        let path = format!("Software\\Outpost\\Viewer\\Devices\\{}", self.device);
        windows_registry::CURRENT_USER.create(path)
    }

    /// The folder on the device where the last transfer went.
    pub fn folder(&self) -> Option<String> {
        self.key().and_then(|k| k.get_string(FOLDER)).ok()
    }

    pub fn keep_folder(&self, folder: &str) {
        if let Err(e) = self.key().and_then(|k| k.set_string(FOLDER, folder)) {
            tracing::warn!(error = %e, "cannot remember a folder");
        }
    }

    pub fn popped(&self) -> Vec<(u32, Spot)> {
        let read = || -> windows_registry::Result<Vec<(u32, Spot)>> {
            let key = self.key()?;
            let known = key.values()?.filter_map(|(name, value)| {
                let text = String::try_from(value).ok()?;
                Some((name.parse().ok()?, Spot::read(&text)?))
            });
            Ok(known.collect())
        };
        read().unwrap_or_default()
    }

    pub fn keep(&self, display: u32, spot: Spot) {
        let write = || self.key()?.set_string(display.to_string(), spot.write());
        if let Err(e) = write() {
            tracing::warn!(error = %e, "cannot remember a window");
        }
    }

    pub fn forget(&self, display: u32) {
        // There may be nothing to forget.
        let _ = self.key().and_then(|k| k.remove_value(display.to_string()));
    }
}

/// The folder on this computer that screenshots go into.
#[cfg(windows)]
pub fn shots_folder() -> Option<std::path::PathBuf> {
    let key = windows_registry::CURRENT_USER.open(SETTINGS).ok()?;
    key.get_string(SCREENSHOTS).ok().map(Into::into)
}

#[cfg(windows)]
pub fn keep_shots_folder(folder: &std::path::Path) {
    let key = windows_registry::CURRENT_USER.create(SETTINGS);
    let kept = key.and_then(|k| k.set_string(SCREENSHOTS, folder.to_string_lossy()));
    if let Err(e) = kept {
        tracing::warn!(error = %e, "cannot remember a folder");
    }
}

#[cfg(not(windows))]
pub fn shots_folder() -> Option<std::path::PathBuf> {
    None
}

#[cfg(not(windows))]
pub fn keep_shots_folder(folder: &std::path::Path) {
    tracing::debug!(?folder, "not kept");
}

/// Nowhere to keep it yet.
#[cfg(not(windows))]
impl Memory {
    pub fn folder(&self) -> Option<String> {
        None
    }

    pub fn keep_folder(&self, folder: &str) {
        tracing::debug!(self.device, folder, "not kept");
    }

    pub fn popped(&self) -> Vec<(u32, Spot)> {
        Vec::new()
    }

    pub fn keep(&self, id: u32, spot: Spot) {
        tracing::debug!(self.device, id, spot = spot.write(), "not kept");
    }

    pub fn forget(&self, id: u32) {
        tracing::debug!(self.device, id, "not kept");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn displays(ids: &[u32]) -> Vec<Display> {
        ids.iter()
            .map(|id| Display {
                id: *id,
                ..Display::default()
            })
            .collect()
    }

    fn here(choice: &Choice, all: &[Display]) -> Vec<u32> {
        let shown = shown_in(choice.shows, all, &choice.popped);
        shown.iter().map(|d| d.id).collect()
    }

    #[test]
    fn one_that_has_its_own_window_leaves_the_others() {
        let all = displays(&[7, 8, 9]);
        let mut choice = Choice::default();
        assert_eq!(choice.wanted(&all), (true, vec![]));
        assert!(choice.pop_out(8) && !choice.pop_out(8));
        assert_eq!(here(&choice, &all), [7, 9]);
        assert_eq!(choice.wanted(&all), (true, vec![]));
        choice.shows = Shows::One(9);
        assert_eq!(here(&choice, &all), [9]);
        assert_eq!(choice.wanted(&all), (false, vec![9, 8]));
        choice.put_back(8);
        assert_eq!(choice.wanted(&all), (false, vec![9]));
        // The one it shows goes: it shows the rest.
        choice.pop_out(9);
        assert_eq!(
            (choice.shows, here(&choice, &all)),
            (Shows::All, vec![7, 8])
        );
    }

    #[test]
    fn a_monitor_that_is_gone_takes_its_window_with_it() {
        let mut choice = Choice::default();
        choice.pop_out(8);
        choice.shows = Shows::One(9);
        assert!(choice.follow(&displays(&[7, 8, 9])).is_empty());
        assert_eq!(choice.follow(&displays(&[7])), [8]);
        assert_eq!(choice, Choice::default());
    }

    #[test]
    fn places_are_read_as_they_were_written() {
        let spot = Spot {
            x: -1900,
            y: 20,
            width: 1280,
            height: 760,
        };
        assert_eq!(Spot::read(&spot.write()), Some(spot));
        for bad in ["", "1 2 3", "1 2 3 4 5", "1 2 -3 4", "a b c d"] {
            assert_eq!(Spot::read(bad), None, "{bad}");
        }
        assert!(spot.is_on((-1920, 0), (1920, 1080)));
        assert!(!spot.is_on((0, 0), (1920, 1080)));
        assert!(Memory::of("..\\..\\Run").is_none() && Memory::of("").is_none());
        assert!(Memory::of("0192f0c4-0000-7000-8000-0000000000e1").is_some());
    }
}
