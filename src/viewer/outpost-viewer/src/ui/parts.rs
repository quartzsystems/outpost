// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What every toolbar is made of: a strip of buttons at the top edge, the
//! panel that opens below one of them, and the tiles in it. Later milestones
//! add buttons and tiles, and need nothing new here for that.

use egui::{
    Align, Align2, Area, Color32, Context, FontId, Frame, Id, Margin, Order, Rect, Response,
    RichText, ScrollArea, Sense, Stroke, StrokeKind, TextureId, Ui, pos2, text::LayoutJob, vec2,
};

use super::{icons::Icon, theme};
use crate::place;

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

/// `busy`: something of its panel is running.
fn button(ui: &mut Ui, button: Button, open: bool, busy: bool) -> Response {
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
    if busy {
        let at = rect.right_top() + vec2(-8.0, 7.0);
        ui.painter().circle_filled(at, 3.5, theme::ACCENT);
    }
    // The panel says the same.
    if open {
        response
    } else {
        response.on_hover_text(button.name)
    }
}

/// The strip at the top edge, with whatever `fill` adds; where it is.
pub fn strip(context: &Context, fill: impl FnOnce(&mut Ui)) -> Rect {
    Area::new(Id::unique("strip"))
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
                        ui.set_min_height(BUTTON.y);
                        fill(ui);
                    });
                });
        })
        .response
        .rect
}

/// A panel stays for so many seconds after the pointer has left it and its icon:
/// the way from one to the other leads over neither.
const LINGERS: f64 = 0.3;

/// The strip and which of its panels is open. The pointer opens a panel by coming
/// to its icon, and closes it by leaving. A click pins it.
#[derive(Default)]
pub struct Strip {
    pub open: Option<usize>,
    /// It stays, wherever the pointer goes.
    pub pinned: bool,
    /// The tile whose choices are shown below it.
    pub unfolded: bool,
    /// The icon the pointer is on.
    over: Option<usize>,
    /// Its panel was just closed there: the pointer has to come anew.
    done_with: Option<usize>,
    /// Since when the pointer is neither on the open panel nor on an icon.
    left: Option<f64>,
}

impl Strip {
    /// Opens a panel that stays.
    pub fn pin(&mut self, panel: usize) {
        if self.open != Some(panel) {
            self.unfolded = false;
        }
        self.open = Some(panel);
        self.pinned = true;
        self.left = None;
    }

    pub fn close(&mut self) {
        self.open = None;
        self.pinned = false;
        self.unfolded = false;
        self.left = None;
        self.done_with = self.over;
    }

    /// The pointer is on this icon, or on none, and may have clicked it.
    fn point(&mut self, over: Option<usize>, clicked: bool, held: bool) {
        self.over = over;
        if self.done_with.is_some() && self.done_with != over {
            self.done_with = None;
        }
        let Some(i) = over else { return };
        if clicked {
            if self.open == Some(i) && self.pinned {
                self.close();
            } else {
                self.pin(i);
            }
        } else if !held && !self.pinned && !self.unfolded && self.done_with != Some(i) {
            self.open = Some(i);
        }
    }

    /// Closes the panel if the pointer has been away for long enough, or says
    /// how long that will take.
    fn leave(&mut self, away: bool, now: f64) -> Option<f64> {
        if !away || self.pinned || self.unfolded || self.open.is_none() {
            self.left = None;
            return None;
        }
        let rest = LINGERS - (now - *self.left.get_or_insert(now));
        if rest > 0.0 {
            return Some(rest);
        }
        self.close();
        None
    }

    /// Draws the strip and the open panel, whose content `fill` adds.
    pub fn show(
        &mut self,
        context: &Context,
        buttons: &[(Button, bool)],
        fill: impl FnOnce(usize, &mut Ui),
    ) {
        let (mut over, mut clicked) = (None, false);
        let strip = strip(context, |ui| {
            for (i, (b, busy)) in buttons.iter().enumerate() {
                let response = button(ui, *b, self.open == Some(i), *busy);
                if response.hovered() || response.clicked() {
                    over = Some(i);
                    clicked = response.clicked();
                }
            }
        });
        // Whoever drags something on the picture does not mean the toolbar.
        let held = context.input(|i| i.pointer.any_down());
        self.point(over, clicked, held);
        let Some((open, (button, _))) = self.open.and_then(|i| Some((i, buttons.get(i)?))) else {
            return;
        };
        let panel = Area::new(Id::unique(("panel", open)))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_TOP, vec2(0.0, strip.bottom() + 6.0))
            .show(context, |ui| {
                // Otherwise it has what it took before, whatever is in it now.
                let below = context.content_rect().bottom() - strip.bottom();
                ui.set_max_height((below - 20.0).max(120.0));
                Frame::new()
                    .fill(theme::SURFACE)
                    .stroke(Stroke::new(1.0, theme::BORDER))
                    .corner_radius(theme::RADIUS)
                    .shadow(theme::SHADOW)
                    .inner_margin(theme::MD)
                    .show(ui, |ui| {
                        let title = RichText::new(button.name).family(theme::bold());
                        ui.label(title.size(theme::NORMAL).color(Color32::WHITE));
                        // In a low window it has to be scrolled.
                        ScrollArea::vertical().show(ui, |ui| fill(open, ui));
                    });
            });
        let (at, now) = context.input(|i| (i.pointer.latest_pos(), i.time));
        let on_panel = at.is_some_and(|at| panel.response.rect.contains(at));
        // Somebody who types there, or drags something, is not done with it.
        let works = held || context.egui_wants_keyboard_input();
        let away = over.is_none() && !on_panel && !works;
        let was = self.open;
        if let Some(rest) = self.leave(away, now) {
            context.request_repaint_after_secs(rest as f32);
        } else if self.open != was {
            context.request_repaint();
        }
    }
}

/// What the tiles or choices below are for.
pub fn heading(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(theme::SMALL).color(theme::DIMMED));
}

/// How large the picture is shown, between the buttons that change it.
pub fn percent(ui: &mut Ui, scale: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(44.0, 26.0), Sense::hover());
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        format!("{:.0}%", scale * 100.0),
        FontId::proportional(theme::SMALL),
        theme::TEXT,
    );
}

/// Something to choose by its picture.
pub struct Card<'a> {
    pub label: &'a str,
    pub more: &'a str,
    pub chosen: bool,
    /// A small button in its corner.
    pub control: Option<(Icon, &'static str)>,
}

#[derive(Default)]
pub struct CardDone {
    pub chosen: bool,
    pub control: bool,
}

pub const CARD: egui::Vec2 = vec2(148.0, 112.0);

/// Draws a card. `pictures` says what is where in the room it is given, in
/// points; without a picture there is an empty screen.
pub fn card(
    ui: &mut Ui,
    card: &Card<'_>,
    pictures: impl FnOnce(place::Area) -> Vec<(place::Area, Option<TextureId>)>,
) -> CardDone {
    let (rect, response) = ui.allocate_exact_size(CARD, Sense::click());
    let fill = if response.hovered() {
        theme::BORDER
    } else {
        theme::RAISED
    };
    let edge = if card.chosen {
        Stroke::new(2.0, theme::ACCENT)
    } else {
        Stroke::new(1.0, theme::BORDER)
    };
    let painter = ui.painter();
    painter.rect(rect, theme::RADIUS, fill, edge, StrokeKind::Inside);
    let room = Rect::from_min_size(rect.min, vec2(CARD.x, 84.0)).shrink(8.0);
    let pictures = pictures(place::Area {
        x: room.left(),
        y: room.top(),
        width: room.width(),
        height: room.height(),
    });
    let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    for (at, picture) in pictures {
        let at = Rect::from_min_size(pos2(at.x, at.y), vec2(at.width, at.height)).shrink(0.5);
        painter.rect_filled(at, 0.0, theme::AROUND);
        if let Some(id) = picture {
            painter.image(id, at, whole, Color32::WHITE);
        }
    }
    let line = pos2(rect.left() + 8.0, rect.bottom() - 16.0);
    let label = painter.text(
        line,
        Align2::LEFT_CENTER,
        card.label,
        FontId::new(theme::SMALL, theme::bold()),
        Color32::WHITE,
    );
    painter.text(
        pos2(label.right() + 6.0, line.y),
        Align2::LEFT_CENTER,
        card.more,
        FontId::proportional(theme::SMALL),
        theme::DIMMED,
    );
    let mut control = false;
    if let Some((icon, name)) = card.control {
        let at = Rect::from_center_size(
            pos2(rect.right() - 17.0, rect.bottom() - 16.0),
            vec2(24.0, 24.0),
        );
        let id = ui.scope_id().with(("control", card.label));
        let pointed = ui.interact(at, id, Sense::click()).on_hover_text(name);
        let color = if pointed.hovered() {
            Color32::WHITE
        } else {
            theme::TEXT
        };
        icon.paint(ui.painter(), at.shrink(4.0), color);
        control = pointed.clicked();
    }
    CardDone {
        chosen: response.clicked() && !control,
        control,
    }
}

/// What a tile does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Does<'a> {
    Action,
    /// It is on or off.
    Switch(bool),
    /// Nothing, for this reason.
    Not(&'a str),
}

/// An icon with its label; whether it was clicked.
pub fn tile(ui: &mut Ui, icon: Icon, label: &str, does: Does<'_>) -> bool {
    let not = match does {
        Does::Not(why) => Some(why),
        _ => None,
    };
    let sense = if not.is_some() {
        Sense::hover()
    } else {
        Sense::click()
    };
    let (rect, response) = ui.allocate_exact_size(TILE, sense);
    let on = does == Does::Switch(true);
    let fill = if not.is_none() && response.hovered() {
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
    } else if not.is_some() {
        theme::DIMMED
    } else if response.hovered() {
        Color32::WHITE
    } else {
        theme::TEXT
    };
    let mut words = LayoutJob::simple(
        label.to_owned(),
        FontId::proportional(theme::SMALL),
        match (on, not) {
            (true, _) => theme::ACCENT,
            (_, Some(_)) => theme::DIMMED,
            _ => theme::TEXT,
        },
        TILE.x - 8.0,
    );
    words.halign = Align::Center;
    let text = ui.painter().layout_job(words);
    // A second line has its room from above.
    let up = if text.rows.len() > 1 { 7.0 } else { 0.0 };
    let middle = rect.center_top() + vec2(0.0, 25.0 - up);
    icon.paint(
        ui.painter(),
        Rect::from_center_size(middle, vec2(24.0, 24.0)),
        color,
    );
    let at = rect.center_top() + vec2(0.0, 45.0 - up);
    ui.painter().galley(at, text, theme::TEXT);
    if let Some(why) = not {
        response.on_hover_text(why);
        return false;
    }
    response.clicked()
}

/// One of several choices, in a list of them; why it cannot be chosen is told
/// when it is pointed at.
pub fn entry(ui: &mut Ui, label: &str, more: &str, chosen: bool, unavailable: &str) -> bool {
    let can = unavailable.is_empty();
    let size = vec2(ui.available_width().clamp(280.0, 460.0), 28.0);
    let sense = if can { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    let fill = if can && response.hovered() {
        theme::BORDER
    } else {
        theme::RAISED
    };
    let edge = if chosen {
        Stroke::new(2.0, theme::ACCENT)
    } else {
        Stroke::new(1.0, theme::BORDER)
    };
    let painter = ui.painter();
    painter.rect(rect, theme::RADIUS, fill, edge, StrokeKind::Inside);
    let painter = painter.with_clip_rect(rect.shrink(4.0));
    let color = if can { Color32::WHITE } else { theme::DIMMED };
    painter.text(
        rect.left_center() + vec2(10.0, 0.0),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(theme::SMALL),
        color,
    );
    painter.text(
        rect.right_center() - vec2(10.0, 0.0),
        Align2::RIGHT_CENTER,
        more,
        FontId::proportional(theme::SMALL),
        theme::DIMMED,
    );
    if can {
        response.clicked()
    } else {
        response.on_hover_text(unavailable);
        false
    }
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

/// How wide a dialog is within.
pub const DIALOG: f32 = 484.0;

/// What stands in the middle of the window until it is dealt with.
pub fn dialog(context: &Context, title: &str, fill: impl FnOnce(&mut Ui)) {
    Area::new(Id::unique("dialog"))
        .order(Order::Foreground)
        .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .show(context, |ui| {
            Frame::new()
                .fill(theme::SURFACE)
                .stroke(Stroke::new(1.0, theme::BORDER))
                .corner_radius(theme::RADIUS)
                .shadow(theme::SHADOW)
                .inner_margin(theme::MD)
                .show(ui, |ui| {
                    ui.set_width(DIALOG);
                    let title = RichText::new(title).family(theme::bold());
                    ui.label(title.size(theme::NORMAL).color(Color32::WHITE));
                    fill(ui);
                });
        });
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panel_follows_the_pointer() {
        let mut strip = Strip::default();
        strip.point(Some(1), false, false);
        assert_eq!(strip.open, Some(1));
        // At once, not after a while.
        strip.point(Some(2), false, false);
        assert_eq!(strip.open, Some(2));
        // On its way to the panel it is on neither.
        strip.point(None, false, false);
        assert!(strip.leave(true, 10.0).is_some());
        assert_eq!(strip.leave(false, 10.2), None);
        assert_eq!(strip.open, Some(2), "it has arrived there");
        assert!(strip.leave(true, 11.0).is_some());
        assert!(strip.leave(true, 11.29).is_some());
        assert_eq!(strip.open, Some(2));
        assert_eq!(strip.leave(true, 11.31), None);
        assert_eq!(strip.open, None);
    }

    #[test]
    fn a_click_pins_it_and_another_lets_it_go() {
        let mut strip = Strip::default();
        strip.point(Some(1), false, false);
        strip.point(Some(1), true, false);
        assert_eq!((strip.open, strip.pinned), (Some(1), true));
        strip.point(None, false, false);
        assert_eq!(strip.leave(true, 0.0), None);
        assert_eq!(strip.leave(true, 9.0), None);
        // Neither do the icons on the way change it, unless they are clicked.
        strip.point(Some(2), false, false);
        assert_eq!(strip.open, Some(1));
        strip.point(Some(2), true, false);
        assert_eq!((strip.open, strip.pinned), (Some(2), true));
        strip.point(Some(2), true, false);
        assert_eq!((strip.open, strip.pinned), (None, false));
        // The pointer is still there, and has to come back to open it again.
        strip.point(Some(2), false, false);
        assert_eq!(strip.open, None);
        strip.point(None, false, false);
        strip.point(Some(2), false, false);
        assert_eq!(strip.open, Some(2));
    }

    #[test]
    fn what_is_in_use_stays_and_what_is_dragged_opens_nothing() {
        let mut strip = Strip::default();
        strip.point(Some(3), false, true);
        assert_eq!(strip.open, None);
        strip.point(Some(3), false, false);
        strip.unfolded = true;
        strip.point(Some(4), false, false);
        assert_eq!((strip.open, strip.unfolded), (Some(3), true));
        assert_eq!(strip.leave(true, 0.0), None);
        assert_eq!(strip.leave(true, 5.0), None);
        assert_eq!(strip.open, Some(3));
        strip.close();
        assert!(!strip.unfolded);
    }
}
