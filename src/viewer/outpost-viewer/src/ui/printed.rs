// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What was printed at the device, in a corner of the picture: to be printed
//! here, saved or discarded.

use egui::{
    Align, Align2, Area, Color32, Context, Frame, Id, Label, Layout, Order, RichText, ScrollArea,
    Stroke, Ui, vec2,
};

use super::{
    icons::Icon,
    parts::{choice, small},
    theme,
};
use crate::prints::{Print, PrintWish, State};

const WIDTH: f32 = 300.0;

/// `above` whatever else is in that corner.
pub fn show(context: &Context, state: &State, above: f32) -> Option<PrintWish> {
    let mut wish = None;
    if state.all.is_empty() {
        return None;
    }
    Area::new(Id::unique("printed"))
        .order(Order::Foreground)
        .anchor(Align2::RIGHT_BOTTOM, vec2(-12.0, -12.0 - above))
        .show(context, |ui| {
            Frame::new()
                .fill(theme::SURFACE)
                .stroke(Stroke::new(1.0, theme::BORDER))
                .corner_radius(theme::RADIUS)
                .shadow(theme::SHADOW)
                .inner_margin(theme::MD)
                .show(ui, |ui| {
                    ui.set_width(WIDTH);
                    let title = RichText::new("Printed at the device").family(theme::bold());
                    ui.label(title.size(theme::NORMAL).color(Color32::WHITE));
                    ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                        for print in &state.all {
                            wish = one(ui, print).or(wish);
                        }
                    });
                });
        });
    wish
}

fn one(ui: &mut Ui, print: &Print) -> Option<PrintWish> {
    let mut wish = None;
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if !print.busy && small(ui, Icon::Trash, "Discard") {
                wish = Some(PrintWish::Discard(print.number));
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let name = RichText::new(&print.name).color(Color32::WHITE);
                ui.add(Label::new(name.size(theme::SMALL)).truncate());
            });
        });
    });
    ui.horizontal(|ui| {
        let pages = match print.pages {
            0 => String::new(),
            1 => "1 page".into(),
            n => format!("{n} pages"),
        };
        let pages = if print.busy { "Printing".into() } else { pages };
        ui.label(RichText::new(pages).size(theme::SMALL).color(theme::DIMMED));
        if !print.busy {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if choice(ui, "Save as PDF", false) {
                    wish = Some(PrintWish::Save(print.number));
                }
                if choice(ui, "Print", false) {
                    wish = Some(PrintWish::Print(print.number));
                }
            });
        }
    });
    wish
}
