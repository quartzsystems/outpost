// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The toolbar of a session's first window, with View and Essentials, and the
//! small bar of a window that has one monitor.

use egui::{Context, TextureId, Ui};
use wire::remote::Display;

use super::{
    icons::Icon,
    parts::{Button, Card, Does, Strip, card, choice, heading, percent, small, strip, tile},
};
use crate::{
    pane::Shows,
    place::{Area, Desk, STEPS, Zoom, place},
};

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

/// How somebody wants to see a window.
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
    Show(Shows),
    /// Give this monitor a window of its own.
    PopOut(u32),
    /// Close this window, and have its monitor with the others again.
    PutBack,
}

/// One of the device's monitors, to choose from.
pub struct Monitor {
    /// As people count them.
    pub number: usize,
    pub display: Display,
    pub picture: Option<TextureId>,
    pub popped: bool,
}

/// Draws the toolbar; what was asked for. `scale` is how large the picture is
/// now.
pub fn show(
    context: &Context,
    strip: &mut Strip,
    view: &mut View,
    scale: f32,
    monitors: &[Monitor],
    shows: Shows,
) -> Option<Wish> {
    let mut wish = None;
    strip.show(context, &BUTTONS, |open, ui| match open {
        0 => {
            heading(ui, "Select Monitors");
            wish = select(ui, monitors, shows);
            heading(ui, "Zoom");
            zoom(ui, view, scale);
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
    if wish == Some(Wish::SecureAttention) {
        strip.open = None;
    }
    wish
}

fn zoom(ui: &mut Ui, view: &mut View, scale: f32) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if small(ui, Icon::Minus, "Smaller") {
            view.zoom = view.zoom.step(false, scale);
        }
        percent(ui, scale);
        if small(ui, Icon::Plus, "Larger") {
            view.zoom = view.zoom.step(true, scale);
        }
        ui.add_space(6.0);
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
    });
}

/// All of them, or one, each with its picture.
fn select(ui: &mut Ui, monitors: &[Monitor], shows: Shows) -> Option<Wish> {
    let mut wish = None;
    ui.horizontal_wrapped(|ui| {
        let desk = Desk::of(monitors.iter().map(|m| m.display.clone()).collect());
        let all = card(
            ui,
            &Card {
                label: "All",
                more: "",
                chosen: shows == Shows::All,
                control: None,
            },
            |room| {
                let placed = place(desk.size, room, Zoom::Fit, (0.0, 0.0));
                monitors
                    .iter()
                    .map(|m| (desk.area(&m.display, &placed), m.picture))
                    .collect()
            },
        );
        if all.chosen {
            wish = Some(Wish::Show(Shows::All));
        }
        for m in monitors {
            let id = m.display.id;
            let more = if m.popped {
                "In its own window".to_owned()
            } else {
                format!("{} × {}", m.display.width, m.display.height)
            };
            let one = card(
                ui,
                &Card {
                    label: &m.number.to_string(),
                    more: &more,
                    chosen: shows == Shows::One(id),
                    control: (!m.popped).then_some((Icon::ExternalLink, "Pop out")),
                },
                |room: Area| {
                    let size = (m.display.width, m.display.height);
                    vec![(place(size, room, Zoom::Fit, (0.0, 0.0)).at, m.picture)]
                },
            );
            if one.control {
                wish = Some(Wish::PopOut(id));
            } else if one.chosen {
                wish = Some(Wish::Show(Shows::One(id)));
            }
        }
    });
    wish
}

/// The bar of a window that has one monitor to itself.
pub fn bar(context: &Context, number: usize, view: &mut View, scale: f32) -> Option<Wish> {
    let mut wish = None;
    strip(context, |ui| {
        ui.add_space(6.0);
        ui.label(format!("Monitor {number}"));
        ui.add_space(6.0);
        if small(ui, Icon::Minus, "Smaller") {
            view.zoom = view.zoom.step(false, scale);
        }
        percent(ui, scale);
        if small(ui, Icon::Plus, "Larger") {
            view.zoom = view.zoom.step(true, scale);
        }
        if choice(ui, "Fit", view.zoom == Zoom::Fit) {
            view.zoom = Zoom::Fit;
        }
        ui.add_space(6.0);
        let (icon, name) = if view.full_screen {
            (Icon::Minimize, "Leave Full Screen")
        } else {
            (Icon::Maximize, "Full Screen")
        };
        if small(ui, icon, name) {
            view.full_screen = !view.full_screen;
        }
        if small(ui, Icon::ArrowBackUp, "Put Back") {
            wish = Some(Wish::PutBack);
        }
    });
    wish
}
