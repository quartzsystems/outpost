// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Sound: hearing what the device plays, and how loud.

use egui::{Slider, Ui};

use super::{
    icons::Icon,
    parts::{Does, heading, tile},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundWish {
    Hear(bool),
    /// In percent.
    Volume(u8),
}

pub fn panel(ui: &mut Ui, does: Does<'_>, volume: u8) -> Option<SoundWish> {
    let mut wish = None;
    if tile(ui, Icon::Volume, "Device Sound", does) {
        wish = Some(SoundWish::Hear(does == Does::Switch(false)));
    }
    heading(ui, "Volume");
    let mut now = volume;
    ui.spacing_mut().slider_width = 180.0;
    ui.add(Slider::new(&mut now, 0..=100).suffix("%"));
    if now != volume {
        wish = Some(SoundWish::Volume(now));
    }
    wish
}
