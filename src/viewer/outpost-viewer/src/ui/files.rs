// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! File Transfer: its panel, the browser for the device's folders, and the
//! question about a file that is there already.

use client::Going;
use egui::{
    Align, Align2, Area, Color32, Context, FontId, Frame, Id, Layout, Order, ProgressBar, Rect,
    RichText, ScrollArea, Sense, Stroke, StrokeKind, Ui, vec2,
};
use wire::remote::{Existing, FileExists, FolderEntry};

use super::{
    icons::Icon,
    parts::{Does, choice, heading, small, tile, wide},
    theme,
};
use crate::transfers::{Browser, FileWish, Purpose, Row, State, sized};

const WIDTH: f32 = 484.0;
const ROW: f32 = 26.0;

/// The panel. `cannot`: why there are no files, for people.
pub fn panel(ui: &mut Ui, state: &State, cannot: Option<&str>) -> Option<FileWish> {
    let mut wish = None;
    let does = cannot.map_or(Does::Action, Does::Not);
    ui.horizontal(|ui| {
        for (icon, label, what) in [
            (Icon::FileUpload, "Send Files", FileWish::PickFiles),
            (Icon::FolderUp, "Send Folder", FileWish::PickFolder),
            (Icon::FileDownload, "Receive Files", FileWish::ReceiveFiles),
            (Icon::FolderDown, "Receive Folder", FileWish::ReceiveFolder),
        ] {
            if tile(ui, icon, label, does) {
                wish = Some(what);
            }
        }
    });
    heading(ui, "Transfers");
    if state.rows.is_empty() {
        let text = "None in this session yet. Files dropped onto the picture are sent, too.";
        ui.label(RichText::new(text).size(theme::SMALL));
    }
    for row in &state.rows {
        wish = one(ui, row).or(wish);
    }
    if state.is_running() {
        let often = std::time::Duration::from_millis(250);
        ui.ctx().request_repaint_after(often);
    }
    wish
}

/// How a transfer stands, in words.
fn stands(row: &Row) -> (String, Color32) {
    let (bytes, all) = row.size();
    let failed = match row.failed() {
        0 => String::new(),
        1 => ", 1 file failed".into(),
        n => format!(", {n} files failed"),
    };
    let color = if failed.is_empty() {
        theme::DIMMED
    } else {
        theme::TROUBLE
    };
    match &row.transfer.state {
        Going::On => {
            let of = all.map_or_else(String::new, |all| format!(" of {}", sized(all)));
            let speed = sized(row.speed);
            (format!("{}{of}, {speed}/s{failed}", sized(bytes)), color)
        }
        Going::Done => (format!("{}{failed}", sized(bytes)), color),
        Going::Cancelled => ("Cancelled".into(), theme::DIMMED),
        Going::Failed(why) => (format!("Failed: {why}"), theme::TROUBLE),
    }
}

fn one(ui: &mut Ui, row: &Row) -> Option<FileWish> {
    let mut wish = None;
    let transfer = &row.transfer;
    let frame = Frame::new()
        .fill(theme::RAISED)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .corner_radius(theme::RADIUS)
        .inner_margin(8.0);
    frame.show(ui, |ui| {
        ui.set_width(WIDTH - 16.0);
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.horizontal(|ui| {
            let (rect, response) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
            let (icon, way) = if transfer.to_device {
                (Icon::FileUpload, "To the device")
            } else {
                (Icon::FileDownload, "From the device")
            };
            icon.paint(ui.painter(), rect, theme::TEXT);
            response.on_hover_text(format!("{way}, into {}", transfer.folder));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let control = match transfer.state {
                    Going::On => Some((Icon::X, "Cancel", FileWish::Cancel(transfer.id))),
                    Going::Done => Some((
                        Icon::FolderOpen,
                        "Show in Folder",
                        FileWish::Reveal(transfer.id),
                    )),
                    _ => None,
                };
                if let Some((icon, name, what)) = control
                    && small(ui, icon, name)
                {
                    wish = Some(what);
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let name = RichText::new(&transfer.name).color(Color32::WHITE);
                    ui.add(egui::Label::new(name.size(theme::SMALL)).truncate());
                });
            });
        });
        if transfer.state == Going::On {
            let (bytes, all) = row.size();
            #[allow(clippy::cast_precision_loss)]
            let part = all.map_or(0.0, |all| bytes as f32 / all.max(1) as f32);
            let bar = ProgressBar::new(part)
                .desired_height(4.0)
                .fill(theme::ACCENT);
            ui.add(bar);
        }
        let (text, color) = stands(row);
        let text = RichText::new(text).size(theme::SMALL).color(color);
        let label = ui.add(egui::Label::new(text).truncate());
        if let Some(trouble) = &row.trouble {
            label.on_hover_text(trouble);
        }
    });
    wish
}

/// What stands in the middle of the window until it is dealt with.
fn dialog(context: &Context, title: &str, fill: impl FnOnce(&mut Ui)) {
    Area::new(Id::unique("files"))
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
                    ui.set_width(WIDTH);
                    let title = RichText::new(title).family(theme::bold());
                    ui.label(title.size(theme::NORMAL).color(Color32::WHITE));
                    fill(ui);
                });
        });
}

pub fn browser(context: &Context, device: &str, browser: &Browser) -> Option<FileWish> {
    let mut wish = None;
    let (title, done) = match &browser.purpose {
        Purpose::Send(_) => (format!("Send to a folder on {device}"), "Send Here"),
        Purpose::ReceiveFiles => (format!("Receive files from {device}"), "Receive"),
        Purpose::ReceiveFolder => (format!("Receive a folder from {device}"), "Receive"),
        Purpose::Look => (format!("Files on {device}"), "Close"),
    };
    dialog(context, &title, |ui| {
        ui.horizontal(|ui| {
            if !browser.path.is_empty() && small(ui, Icon::ArrowUp, "Up") {
                wish = Some(FileWish::Open(browser.parent.clone()));
            }
            if choice(ui, "Drives", browser.path.is_empty()) {
                wish = Some(FileWish::Open(String::new()));
            }
            let path = RichText::new(&browser.path).size(theme::SMALL);
            ui.add(egui::Label::new(path).truncate());
        });
        let high = (context.content_rect().height() - 220.0).clamp(80.0, 340.0);
        ui.allocate_ui(vec2(WIDTH, high), |ui| {
            ui.set_min_height(high);
            if browser.loading && browser.entries.is_empty() {
                ui.centered_and_justified(|ui| ui.add(egui::Spinner::new().color(theme::ACCENT)));
                return;
            }
            let said = match browser.trouble.as_str() {
                "" if browser.entries.is_empty() => "There is nothing in this folder.".to_owned(),
                "" => String::new(),
                why => format!("This folder cannot be read: {why}."),
            };
            if !said.is_empty() {
                ui.label(RichText::new(said).size(theme::SMALL).color(theme::DIMMED));
                return;
            }
            ui.spacing_mut().item_spacing.y = 0.0;
            ScrollArea::vertical()
                .id_salt(&browser.path)
                .auto_shrink([false, false])
                .show_rows(ui, ROW, browser.entries.len(), |ui, rows| {
                    for i in rows {
                        let entry = &browser.entries[i];
                        let (once, twice) = line(ui, entry, browser.chosen.contains(&i));
                        let picks = entry.folder && browser.purpose != Purpose::ReceiveFolder;
                        if entry.folder && (twice || (once && picks)) {
                            wish = Some(FileWish::Open(entry.path.clone()));
                        } else if once {
                            wish = Some(FileWish::Choose(i));
                        }
                    }
                });
        });
        if browser.purpose == Purpose::ReceiveFolder {
            let hint = "Click a folder to choose it, and twice to open it.";
            ui.label(RichText::new(hint).size(theme::SMALL).color(theme::DIMMED));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if browser.is_ready() {
                if wide(ui, done, true) {
                    wish = Some(FileWish::Done);
                }
            } else {
                ui.add_enabled_ui(false, |ui| wide(ui, done, true));
            }
            if browser.purpose != Purpose::Look && wide(ui, "Cancel", false) {
                wish = Some(FileWish::Close);
            }
        });
    });
    wish
}

/// An entry of a folder; whether it was clicked once, and twice.
fn line(ui: &mut Ui, entry: &FolderEntry, chosen: bool) -> (bool, bool) {
    let size = vec2(ui.available_width(), ROW);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let painter = ui.painter().with_clip_rect(rect);
    if response.hovered() {
        painter.rect_filled(rect, theme::RADIUS, theme::BORDER);
    }
    if chosen {
        let edge = Stroke::new(1.0, theme::ACCENT);
        painter.rect_stroke(rect, theme::RADIUS, edge, StrokeKind::Inside);
    }
    let icon = if entry.folder {
        Icon::Folder
    } else {
        Icon::File
    };
    let at = Rect::from_center_size(rect.left_center() + vec2(16.0, 0.0), vec2(16.0, 16.0));
    icon.paint(&painter, at, theme::TEXT);
    let font = FontId::proportional(theme::SMALL);
    let mut end = rect.right() - 8.0;
    if !entry.folder {
        let size = painter.text(
            rect.right_center() - vec2(8.0, 0.0),
            Align2::RIGHT_CENTER,
            sized(entry.size),
            font.clone(),
            theme::DIMMED,
        );
        end = size.left() - 8.0;
    }
    let mut room = rect;
    room.set_right(end);
    painter.with_clip_rect(room).text(
        rect.left_center() + vec2(32.0, 0.0),
        Align2::LEFT_CENTER,
        &entry.name,
        font,
        Color32::WHITE,
    );
    let twice = response.double_clicked();
    (response.clicked() && !twice, twice)
}

/// What is known of the one that is there and the one that comes.
fn compared(exists: &FileExists) -> String {
    let newer = match exists.new_modified_ns.cmp(&exists.modified_ns) {
        std::cmp::Ordering::Greater => "newer",
        std::cmp::Ordering::Less => "older",
        std::cmp::Ordering::Equal => "as old",
    };
    format!(
        "The one that is there has {}. The one that is being transferred has {} and is {newer}.",
        sized(exists.size),
        sized(exists.new_size),
    )
}

pub fn question(context: &Context, exists: &FileExists, for_all: bool) -> Option<FileWish> {
    let mut wish = None;
    dialog(context, "There is a file of this name already", |ui| {
        ui.label(RichText::new(&exists.path).size(theme::SMALL));
        let about = RichText::new(compared(exists)).size(theme::SMALL);
        ui.label(about.color(theme::DIMMED));
        ui.horizontal(|ui| {
            if choice(ui, "Do the same for all", for_all) {
                wish = Some(FileWish::ForAll(!for_all));
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            for (label, existing) in [
                ("Replace", Existing::Replace),
                ("Keep Both", Existing::KeepBoth),
                ("Skip", Existing::Skip),
            ] {
                if wide(ui, label, false) {
                    wish = Some(FileWish::Decide(existing));
                }
            }
        });
    });
    wish
}
