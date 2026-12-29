// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What every toolbar is made of: a strip of buttons at the top edge, the
//! panel that opens below one of them, and the tiles in it. Later milestones
//! add buttons and tiles, and need nothing new here for that.

use egui::{
    Align2, Area, Color32, Context, FontId, Frame, Id, Margin, Order, Rect, Response, RichText,
    Sense, Stroke, StrokeKind, Ui, vec2,
};

use super::{icons::Icon, theme};

/// The strip's height, which a window that is not full screen keeps free.
pub const STRIP: f32 = 40.0;
const BUTTON: egui::Vec2 = vec2(44.0, 32.0);
const TILE: egui::Vec2 = vec2(116.0, 72.0);

/// A button of the strip.
#[derive(Debug, Clone, Copy)]
pub struct Button {
    pub icon: Icon,
    pub name: &'static str,
}

fn button(ui: &mut Ui, button: Button, open: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(BUTTON, Sense::click());
    let (fill, color) = if open {
        (theme::RAISED, theme::ACCENT)
    } else if response.hovered() {
        (theme::BORDER, Color32::WHITE)
    } else {
        (Color32::TRANSPARENT, theme::TEXT)
    };
    ui.painter().rect_filled(rect, theme::RADIUS, fill);
    let icon = Rect::from_center_size(rect.center(), vec2(20.0, 20.0));
    button.icon.paint(ui.painter(), icon, color);
    // The panel says the same.
    if open {
        response
    } else {
        response.on_hover_text(button.name)
    }
}

/// The strip and which of its panels is open.
#[derive(Default)]
pub struct Strip {
    pub open: Option<usize>,
}

impl Strip {
    /// Draws the strip and the open panel, whose content `fill` adds. How far
    /// down it all reaches.
    pub fn show(
        &mut self,
        context: &Context,
        buttons: &[Button],
        fill: impl FnOnce(usize, &mut Ui),
    ) -> f32 {
        let strip = Area::new(Id::unique("strip"))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_TOP, vec2(0.0, 0.0))
            .show(context, |ui| {
                Frame::new()
                    .fill(theme::SURFACE)
                    .stroke(Stroke::new(1.0, theme::BORDER))
                    .corner_radius(theme::RADIUS)
                    .inner_margin(Margin::symmetric(4, 3))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        ui.horizontal(|ui| {
                            for (i, b) in buttons.iter().enumerate() {
                                if button(ui, *b, self.open == Some(i)).clicked() {
                                    self.open = (self.open != Some(i)).then_some(i);
                                }
                            }
                        });
                    });
            })
            .response
            .rect;
        let Some((open, button)) = self.open.and_then(|i| Some((i, buttons.get(i)?))) else {
            return strip.bottom();
        };
        let panel = Area::new(Id::unique("panel"))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_TOP, vec2(0.0, strip.bottom() + 6.0))
            .show(context, |ui| {
                Frame::new()
                    .fill(theme::SURFACE)
                    .stroke(Stroke::new(1.0, theme::BORDER))
                    .corner_radius(theme::RADIUS)
                    .shadow(theme::SHADOW)
                    .inner_margin(theme::MD)
                    .show(ui, |ui| {
                        let title = RichText::new(button.name).family(theme::bold());
                        ui.label(title.size(theme::NORMAL).color(Color32::WHITE));
                        fill(open, ui);
                    });
            })
            .response
            .rect;
        panel.bottom()
    }
}

/// What a tile does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Does {
    Action,
    /// It is on or off.
    Switch(bool),
}

/// An icon with its label; whether it was clicked.
pub fn tile(ui: &mut Ui, icon: Icon, label: &str, does: Does) -> bool {
    let (rect, response) = ui.allocate_exact_size(TILE, Sense::click());
    let on = does == Does::Switch(true);
    let fill = if response.hovered() {
        theme::BORDER
    } else {
        theme::RAISED
    };
    let border = if on { theme::ACCENT } else { theme::BORDER };
    ui.painter().rect(
        rect,
        theme::RADIUS,
        fill,
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    let color = if on {
        theme::ACCENT
    } else if response.hovered() {
        Color32::WHITE
    } else {
        theme::TEXT
    };
    let middle = rect.center_top() + vec2(0.0, 25.0);
    icon.paint(
        ui.painter(),
        Rect::from_center_size(middle, vec2(24.0, 24.0)),
        color,
    );
    let text = ui.painter().layout(
        label.to_owned(),
        FontId::proportional(theme::SMALL),
        if on { theme::ACCENT } else { theme::TEXT },
        TILE.x - 8.0,
    );
    let at = rect.center_top() + vec2(-text.size().x / 2.0, 45.0);
    ui.painter().galley(at, text, theme::TEXT);
    response.clicked()
}

/// One of several choices, in a row of them.
pub fn choice(ui: &mut Ui, label: &str, chosen: bool) -> bool {
    let font = FontId::proportional(theme::SMALL);
    let color = if chosen {
        theme::ON_ACCENT
    } else {
        theme::TEXT
    };
    let text = ui.painter().layout_no_wrap(label.to_owned(), font, color);
    let size = vec2(text.size().x + 16.0, 26.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let fill = if chosen {
        theme::ACCENT
    } else if response.hovered() {
        theme::BORDER
    } else {
        theme::RAISED
    };
    ui.painter().rect_filled(rect, theme::RADIUS, fill);
    ui.painter()
        .galley(rect.center() - text.size() / 2.0, text, color);
    response.clicked()
}

/// A small button with an icon only.
pub fn small(ui: &mut Ui, icon: Icon, name: &str) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::click());
    let (fill, color) = if response.hovered() {
        (theme::BORDER, Color32::WHITE)
    } else {
        (theme::RAISED, theme::TEXT)
    };
    ui.painter().rect_filled(rect, theme::RADIUS, fill);
    let inner = Rect::from_center_size(rect.center(), vec2(16.0, 16.0));
    icon.paint(ui.painter(), inner, color);
    response.on_hover_text(name).clicked()
}

/// A button with words on it; the `main` one is filled with the accent.
pub fn wide(ui: &mut Ui, label: &str, main: bool) -> bool {
    let font = FontId::new(theme::NORMAL, theme::bold());
    let color = if main { theme::ON_ACCENT } else { theme::TEXT };
    let text = ui.painter().layout_no_wrap(label.to_owned(), font, color);
    let size = vec2(text.size().x + 36.0, 36.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let fill = match (main, response.hovered()) {
        (true, false) => theme::ACCENT,
        (true, true) => theme::ACCENT.gamma_multiply(0.85),
        (false, false) => theme::RAISED,
        (false, true) => theme::BORDER,
    };
    ui.painter().rect_filled(rect, theme::RADIUS, fill);
    ui.painter()
        .galley(rect.center() - text.size() / 2.0, text, color);
    response.clicked()
}
