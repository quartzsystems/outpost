// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! How the transfers get on, in a corner of the picture: for as long as there
//! are any, and nobody has to answer anything there.

use std::time::Duration;

use client::Going;
use egui::{
    Align, Align2, Area, Color32, Context, Frame, Id, Label, Layout, Order, ProgressBar, RichText,
    Sense, Stroke, Ui, UiBuilder, vec2,
};

use super::{icons::Icon, parts::small, theme};
use crate::transfers::{FileWish, Row, State, lasts, sized};

const WIDTH: f32 = 320.0;
/// More than these are only counted.
const LINES: usize = 3;
const OFTEN: Duration = Duration::from_millis(250);

#[derive(Default)]
pub struct Done {
    /// It was clicked: whoever did wants to see all of them.
    pub opened: bool,
    pub wish: Option<FileWish>,
    /// How much of the corner it takes.
    pub height: f32,
}

pub fn show(context: &Context, state: &State) -> Done {
    let mut done = Done::default();
    let rows = state.carded();
    if rows.is_empty() {
        return done;
    }
    context.request_repaint_after(OFTEN);
    let area = Area::new(Id::unique("progress"))
        .order(Order::Foreground)
        .anchor(Align2::RIGHT_BOTTOM, vec2(-12.0, -12.0))
        .show(context, |ui| {
            let whole = ui.scope_builder(UiBuilder::new().sense(Sense::click()), |ui| {
                Frame::new()
                    .fill(theme::SURFACE)
                    .stroke(Stroke::new(1.0, theme::BORDER))
                    .corner_radius(theme::RADIUS)
                    .shadow(theme::SHADOW)
                    .inner_margin(theme::SM)
                    .show(ui, |ui| {
                        ui.set_width(WIDTH);
                        ui.spacing_mut().item_spacing.y = 4.0;
                        if let Some((count, part)) = state.overall() {
                            words(ui, &format!("{count} transfers"), theme::TEXT);
                            bar(ui, part);
                            ui.add_space(4.0);
                        }
                        for row in rows.iter().take(LINES) {
                            done.wish = line(ui, state, row).or(done.wish.take());
                        }
                        if rows.len() > LINES {
                            let more = format!("and {} more", rows.len() - LINES);
                            words(ui, &more, theme::DIMMED);
                        }
                    });
            });
            whole.response.clicked()
        });
    done.opened = area.inner && done.wish.is_none();
    done.height = area.response.rect.height();
    done
}

fn words(ui: &mut Ui, text: &str, color: Color32) {
    let text = RichText::new(text).size(theme::SMALL).color(color);
    ui.add(Label::new(text).truncate().selectable(false));
}

fn bar(ui: &mut Ui, part: Option<f32>) {
    let bar = ProgressBar::new(part.unwrap_or(0.0));
    ui.add(bar.desired_height(4.0).fill(theme::ACCENT));
}

/// What is said below a transfer's name, and whether that is trouble.
fn stands(row: &Row) -> (String, bool) {
    if let Some(why) = row.went_wrong() {
        return (why, true);
    }
    if row.transfer.state != Going::On {
        return ("Done".into(), false);
    }
    let mut parts = Vec::new();
    if let Some(part) = row.part() {
        parts.push(format!("{:.0}%", (part * 100.0).floor()));
    }
    parts.push(format!("{}/s", sized(row.speed)));
    parts.extend(row.left().map(lasts));
    (parts.join(", "), false)
}

fn line(ui: &mut Ui, state: &State, row: &Row) -> Option<FileWish> {
    let mut wish = None;
    let transfer = &row.transfer;
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
        let icon = if transfer.to_device {
            Icon::FileUpload
        } else {
            Icon::FileDownload
        };
        icon.paint(ui.painter(), rect, theme::TEXT);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let control = match transfer.state {
                Going::On => Some(("Cancel", FileWish::Cancel(transfer.id))),
                _ if row.went_wrong().is_some() => {
                    Some(("Dismiss", FileWish::Dismiss(transfer.id)))
                }
                _ => None,
            };
            if let Some((name, what)) = control
                && small(ui, Icon::X, name)
            {
                wish = Some(what);
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                words(ui, &row.called(), Color32::WHITE);
            });
        });
    });
    words(ui, &state.way(row), theme::DIMMED);
    if transfer.state == Going::On {
        bar(ui, row.part());
    }
    let (text, trouble) = stands(row);
    let color = if trouble {
        theme::TROUBLE
    } else {
        theme::DIMMED
    };
    words(ui, &text, color);
    ui.add_space(4.0);
    wish
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::atomic::Ordering;

    use client::Transfer;

    use super::*;

    fn transfer(id: u64, name: &str, state: Going) -> Transfer {
        let transfer = Transfer {
            id,
            to_device: true,
            name: name.into(),
            folder: "C:\\Reports".into(),
            progress: std::sync::Arc::default(),
            state,
            place: None,
        };
        let p = &transfer.progress;
        p.all_files.store(1, Ordering::Relaxed);
        p.all_bytes.store(200, Ordering::Relaxed);
        p.bytes.store(50, Ordering::Relaxed);
        transfer
    }

    /// Every text that is drawn, with where it is.
    fn texts(shape: &egui::Shape, into: &mut Vec<(String, egui::Pos2)>) {
        match shape {
            egui::Shape::Text(t) => {
                into.push((t.galley.text().into(), t.visual_bounding_rect().center()));
            }
            egui::Shape::Vec(all) => all.iter().for_each(|s| texts(s, into)),
            _ => {}
        }
    }

    struct Corner(Context);

    impl Corner {
        fn new() -> Self {
            let context = Context::default();
            theme::apply(&context).unwrap();
            Self(context)
        }

        fn draw(
            &self,
            state: &State,
            events: Vec<egui::Event>,
        ) -> (Done, Vec<(String, egui::Pos2)>) {
            let mut done = Done::default();
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1280.0, 760.0));
            let input = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            let mut drawn = self.0.run_ui(input, |ui| {
                let now = show(ui.ctx(), state);
                done.opened |= now.opened;
                done.height = now.height;
                done.wish = done.wish.take().or(now.wish);
            });
            drawn.textures_delta.clear();
            let mut all = Vec::new();
            drawn.shapes.iter().for_each(|s| texts(&s.shape, &mut all));
            (done, all)
        }

        fn said(&self, state: &State) -> Vec<String> {
            self.draw(state, Vec::new());
            let (_, texts) = self.draw(state, Vec::new());
            texts.into_iter().map(|(text, _)| text).collect()
        }

        fn click(&self, state: &State, pos: egui::Pos2) -> Done {
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            };
            self.draw(state, vec![egui::Event::PointerMoved(pos)]);
            self.draw(state, vec![button(true)]);
            self.draw(state, vec![button(false)]).0
        }
    }

    #[test]
    fn one_transfer_has_a_line_and_several_have_a_bar_for_all() {
        let corner = Corner::new();
        let mut state = State::default();
        assert!(corner.said(&state).is_empty());
        assert!(corner.draw(&state, Vec::new()).0.height < 1.0);
        state.transfer(transfer(1, "a.txt", Going::On));
        let said = corner.said(&state);
        assert_eq!(said, ["a.txt", "to C:\\Reports", "25%, 0 B/s"]);
        for id in 2..=5 {
            state.transfer(transfer(id, "b.txt", Going::On));
        }
        let said = corner.said(&state);
        assert_eq!(said[0], "5 transfers");
        assert_eq!(said.iter().filter(|t| t.contains(".txt")).count(), LINES);
        assert_eq!(said.last().unwrap(), "and 2 more");
    }

    #[test]
    fn what_is_done_goes_by_itself_and_what_failed_when_it_is_dismissed() {
        let corner = Corner::new();
        let mut state = State::default();
        state.transfer(transfer(1, "a.txt", Going::Done));
        assert_eq!(corner.said(&state).last().unwrap(), "Done");
        state.rows[0].ended_before(Duration::from_secs(5));
        assert!(corner.said(&state).is_empty());

        state.transfer(transfer(
            2,
            "b.txt",
            Going::Failed("the disk is full".into()),
        ));
        state.rows[0].ended_before(Duration::from_secs(500));
        assert_eq!(corner.said(&state).last().unwrap(), "The disk is full.");
        state.wish(FileWish::Dismiss(2));
        assert!(corner.said(&state).is_empty());
        // Nobody has to be told of what they did themselves.
        state.transfer(transfer(3, "c.txt", Going::Cancelled));
        assert!(corner.said(&state).is_empty());
        assert_eq!(state.rows.len(), 3, "the panel has them all");
    }

    #[test]
    fn a_click_opens_the_panel_and_the_cross_cancels() {
        let corner = Corner::new();
        let mut state = State::default();
        state.transfer(transfer(7, "a.txt", Going::On));
        corner.said(&state);
        let (_, texts) = corner.draw(&state, Vec::new());
        let done = corner.click(&state, texts[1].1);
        assert!(done.opened && done.wish.is_none());
        // It is at the right end of the line with the name.
        let cross = egui::pos2(1280.0 - 12.0 - 12.0 - 13.0, texts[0].1.y);
        let done = corner.click(&state, cross);
        assert_eq!(done.wish, Some(FileWish::Cancel(7)));
        assert!(!done.opened);
        assert!(corner.0.memory(|m| m.focused()).is_none());
    }
}
