// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Capture: a screenshot of what a monitor of the device shows.

use egui::{RichText, Ui};

use super::{
    icons::Icon,
    parts::{Does, choice, entry, heading, tile},
    theme,
    toolbar::Monitor,
};
use crate::shots::{ShotWish, State};

/// `cannot`: why there are none, for people.
pub fn panel(
    ui: &mut Ui,
    state: &State,
    monitors: &[Monitor],
    of: u32,
    cannot: Option<&str>,
) -> Option<ShotWish> {
    let mut wish = None;
    if monitors.len() > 1 {
        heading(ui, "Monitor");
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for m in monitors {
                if choice(ui, &m.number.to_string(), m.display.id == of) {
                    wish = Some(ShotWish::Of(m.display.id));
                }
            }
        });
    }
    let does = cannot.map_or(Does::Action, Does::Not);
    ui.horizontal(|ui| {
        if tile(ui, Icon::DeviceFloppy, "Screenshot to File", does) {
            wish = Some(ShotWish::ToFile);
        }
        if tile(ui, Icon::Copy, "Screenshot to Clipboard", does) {
            wish = Some(ShotWish::ToClipboard);
        }
    });
    if let Some(folder) = &state.folder {
        heading(ui, "Saved in");
        if entry(ui, &folder.display().to_string(), "Change", false, "") {
            wish = Some(ShotWish::ChooseFolder);
        }
    }
    if state.is_waiting() {
        let text = RichText::new("Waiting for the picture");
        ui.label(text.size(theme::SMALL).color(theme::DIMMED));
    }
    wish
}
