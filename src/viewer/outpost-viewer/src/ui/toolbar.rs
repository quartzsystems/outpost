// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! R0's toolbar: View and Essentials.

use egui::{Context, RichText};

use super::{
    icons::Icon,
    parts::{Button, Does, Strip, choice, small, tile},
    theme,
};
use crate::place::{STEPS, Zoom};

const BUTTONS: [Button; 2] = [
    Button {
        icon: Icon::DeviceDesktop,
        name: "View",
    },
    Button {
        icon: Icon::Tools,
        name: "Essentials",
    },
];

/// How somebody wants to see the device.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct View {
    pub zoom: Zoom,
    pub full_screen: bool,
    pub statistics: bool,
}

/// What somebody asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wish {
    SecureAttention,
}

/// Draws the toolbar; how far down it reaches, and what was asked for.
/// `scale` is how large the picture is now.
pub fn show(
    context: &Context,
    strip: &mut Strip,
    view: &mut View,
    scale: f32,
) -> (f32, Option<Wish>) {
    let mut wish = None;
    let bottom = strip.show(context, &BUTTONS, |open, ui| match open {
        0 => {
            ui.label(
                RichText::new("Zoom")
                    .size(theme::SMALL)
                    .color(theme::DIMMED),
            );
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if small(ui, Icon::Minus, "Smaller") {
                    view.zoom = view.zoom.step(false, scale);
                }
                let all = [Zoom::Fit].into_iter().chain(STEPS.map(Zoom::Percent));
                for zoom in all {
                    let label = match zoom {
                        Zoom::Fit => "Fit".to_owned(),
                        Zoom::Percent(p) => format!("{p}%"),
                    };
                    if choice(ui, &label, view.zoom == zoom) {
                        view.zoom = zoom;
                    }
                }
                if small(ui, Icon::Plus, "Larger") {
                    view.zoom = view.zoom.step(true, scale);
                }
            });
            ui.horizontal(|ui| {
                let full = Does::Switch(view.full_screen);
                if tile(ui, Icon::Maximize, "Full Screen", full) {
                    view.full_screen = !view.full_screen;
                }
                let statistics = Does::Switch(view.statistics);
                if tile(ui, Icon::ChartLine, "Statistics", statistics) {
                    view.statistics = !view.statistics;
                }
            });
        }
        _ => {
            if tile(ui, Icon::Keyboard, "Send Ctrl+Alt+Del", Does::Action) {
                wish = Some(Wish::SecureAttention);
            }
        }
    });
    if wish.is_some() {
        strip.open = None;
    }
    (bottom, wish)
}
