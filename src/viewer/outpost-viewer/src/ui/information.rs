// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Information: what this device and this session are.

use egui::{Grid, RichText, Ui};

use super::{
    parts::{heading, wide},
    theme,
};

/// Names and values.
pub type Lines = Vec<(&'static str, String)>;

#[derive(Default)]
pub struct Facts {
    pub device: Lines,
    pub session: Lines,
    /// The device has a page to open.
    pub has_page: bool,
}

/// Whether the device's page is to be opened.
pub fn panel(ui: &mut Ui, facts: &Facts) -> bool {
    ui.set_width(380.0);
    for (title, lines) in [("Device", &facts.device), ("Session", &facts.session)] {
        heading(ui, title);
        Grid::new(title)
            .num_columns(2)
            .min_col_width(110.0)
            .show(ui, |ui| {
                for (name, value) in lines {
                    let name = RichText::new(*name).size(theme::SMALL);
                    ui.label(name.color(theme::DIMMED));
                    let value = if value.is_empty() { "–" } else { value };
                    ui.label(RichText::new(value).size(theme::SMALL));
                    ui.end_row();
                }
            });
    }
    ui.add_space(theme::XS);
    facts.has_page && wide(ui, "Open in Outpost", true)
}
