// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What is said over the picture: the state of the session, the statistics
//! and what the device has to say.

use client::stats::STAGES;
use egui::{
    Align, Align2, Area, Color32, Context, Frame, Grid, Id, Layout, Order, RichText, Stroke, Ui,
    vec2,
};

use super::{parts::wide, theme};

fn card() -> Frame {
    Frame::new()
        .fill(theme::SURFACE)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .corner_radius(theme::RADIUS)
        .shadow(theme::SHADOW)
}

/// In the middle: what is going on, more about it, and what can be done. Which
/// of the choices was made; the first is the main one.
pub fn state(
    context: &Context,
    title: &str,
    more: &str,
    busy: bool,
    choices: &[&str],
) -> Option<usize> {
    let mut chosen = None;
    Area::new(Id::unique("state"))
        .order(Order::Middle)
        .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .show(context, |ui| {
            card().inner_margin(24.0).show(ui, |ui| {
                ui.set_width(340.0);
                ui.vertical_centered(|ui| {
                    if busy {
                        ui.add(egui::Spinner::new().size(28.0).color(theme::ACCENT));
                        ui.add_space(4.0);
                    }
                    ui.label(RichText::new(title).heading().color(Color32::WHITE));
                    if !more.is_empty() {
                        ui.label(RichText::new(more).color(theme::TEXT));
                    }
                });
                if !choices.is_empty() {
                    ui.add_space(8.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        for (i, label) in choices.iter().enumerate() {
                            if wide(ui, label, i == 0) {
                                chosen = Some(i);
                            }
                        }
                    });
                }
            });
        });
    chosen
}

/// At the bottom, for a while.
pub fn notice(context: &Context, text: &str) {
    Area::new(Id::unique("notice"))
        .order(Order::Foreground)
        .interactable(false)
        .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -24.0))
        .show(context, |ui| {
            card().inner_margin(theme::SM).show(ui, |ui| {
                ui.set_max_width(520.0);
                ui.label(text);
            });
        });
}

/// Why typing does nothing at the device, for as long as that is so; above a
/// notice if there is one.
pub fn hint(context: &Context, text: &str, above: bool) {
    let up = if above { -76.0 } else { -24.0 };
    Area::new(Id::unique("hint"))
        .order(Order::Middle)
        .interactable(false)
        .anchor(Align2::CENTER_BOTTOM, vec2(0.0, up))
        .show(context, |ui| {
            card().inner_margin(theme::SM).show(ui, |ui| {
                ui.set_max_width(520.0);
                ui.label(RichText::new(text).color(Color32::WHITE));
            });
        });
}

/// What the Statistics overlay shows.
#[derive(Default)]
pub struct Numbers {
    /// Names and values.
    pub lines: Vec<(&'static str, String)>,
    /// The latest and the worst of the last 5 seconds, in microseconds.
    pub stages: [(Option<i64>, Option<i64>); 7],
    pub input: (Option<i64>, Option<i64>),
}

fn milliseconds(us: Option<i64>) -> String {
    #[allow(clippy::cast_precision_loss)]
    us.map_or_else(|| "–".into(), |us| format!("{:.1}", us as f64 / 1000.0))
}

fn right(ui: &mut Ui, text: String, color: Color32) {
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.label(RichText::new(text).size(theme::SMALL).color(color));
    });
}

pub fn statistics(context: &Context, numbers: &Numbers, top: f32) {
    let small = |text: &str| RichText::new(text).size(theme::SMALL);
    Area::new(Id::unique("statistics"))
        .order(Order::Middle)
        .interactable(false)
        .anchor(Align2::RIGHT_TOP, vec2(-theme::XS, top + theme::XS))
        .show(context, |ui| {
            card().inner_margin(theme::SM).show(ui, |ui| {
                ui.set_width(300.0);
                ui.spacing_mut().item_spacing = vec2(theme::XS, 4.0);
                Grid::new("about").num_columns(2).show(ui, |ui| {
                    for (name, value) in &numbers.lines {
                        ui.label(small(name).color(theme::DIMMED));
                        ui.label(small(value));
                        ui.end_row();
                    }
                });
                ui.add_space(6.0);
                Grid::new("stages")
                    .num_columns(3)
                    .min_col_width(80.0)
                    .show(ui, |ui| {
                        ui.label(small("Delay, ms").color(theme::DIMMED));
                        right(ui, "Latest".into(), theme::DIMMED);
                        right(ui, "Worst of 5 s".into(), theme::DIMMED);
                        ui.end_row();
                        let input = [("Input", numbers.input)];
                        let all = STAGES.into_iter().zip(numbers.stages);
                        for (name, (latest, worst)) in all.chain(input) {
                            let color = if name == "Total" {
                                theme::ACCENT
                            } else {
                                theme::TEXT
                            };
                            ui.label(small(name).color(color));
                            right(ui, milliseconds(latest), color);
                            right(ui, milliseconds(worst), color);
                            ui.end_row();
                        }
                    });
            });
        });
}
