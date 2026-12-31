// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Manage Credentials: what the technician signs in with on this device. It is
//! typed here once, sent to the device and forgotten.

use std::fmt;

use egui::{
    Align, Context, Id, Key, Layout, RichText, TextEdit, Ui, text_edit::TextEditState, vec2,
};
use wire::remote::{CredentialsState, StoreCredentials};
use zeroize::Zeroize;

use super::{
    icons::Icon,
    parts::{DIALOG, Does, dialog, heading, tile, wide},
    theme,
};

/// What is typed until it is sent.
#[derive(Default, Clone, PartialEq, Eq)]
pub struct Form {
    user: String,
    password: String,
    domain: String,
    /// The first field was given the keyboard.
    begun: bool,
}

impl fmt::Debug for Form {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Form").finish_non_exhaustive()
    }
}

impl Drop for Form {
    fn drop(&mut self) {
        self.user.zeroize();
        self.password.zeroize();
        self.domain.zeroize();
    }
}

impl Form {
    fn is_ready(&self) -> bool {
        !self.user.trim().is_empty() && !self.password.is_empty()
    }

    /// Leaves nothing here.
    pub fn take(&mut self) -> StoreCredentials {
        StoreCredentials {
            user: std::mem::take(&mut self.user),
            password: std::mem::take(&mut self.password),
            domain: std::mem::take(&mut self.domain),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialsWish {
    /// Ask for them.
    Prompt,
    Send,
    Forget,
    /// The form is filled in.
    Store,
    Cancel,
}

/// The tiles. `cannot`: why none can be stored, for people; `send`: what
/// sending them does.
pub fn tiles(
    ui: &mut Ui,
    state: Option<&CredentialsState>,
    cannot: Option<&str>,
    send: Does<'_>,
) -> Option<CredentialsWish> {
    let mut wish = None;
    let stored = state.is_some_and(|s| s.stored);
    heading(ui, "Manage Credentials");
    ui.horizontal(|ui| {
        let does = cannot.map_or(Does::Action, Does::Not);
        if tile(ui, Icon::Key, "Prompt For Storage", does) {
            wish = Some(CredentialsWish::Prompt);
        }
        let does = match cannot {
            Some(why) => Does::Not(why),
            None if send == Does::Action && !stored => {
                Does::Not("You have stored no credentials on this device.")
            }
            None => send,
        };
        if tile(ui, Icon::Send, "Send To Screen", does) {
            wish = Some(CredentialsWish::Send);
        }
        if stored && cannot.is_none() && tile(ui, Icon::Trash, "Forget", Does::Action) {
            wish = Some(CredentialsWish::Forget);
        }
    });
    if let Some(s) = state.filter(|s| !s.trouble.is_empty()) {
        let text = RichText::new(format!("That did not work: {}.", s.trouble));
        ui.label(text.size(theme::SMALL).color(theme::TROUBLE));
    }
    wish
}

fn field(ui: &mut Ui, label: &str, text: &mut String, hidden: bool) -> egui::Response {
    heading(ui, label);
    let edit = TextEdit::singleline(text)
        .id(Id::unique(("credentials", label)))
        .password(hidden)
        .char_limit(256)
        .desired_width(f32::INFINITY);
    ui.add(edit)
}

/// Asks for them.
pub fn form(
    context: &Context,
    device: &str,
    stored: bool,
    form: &mut Form,
) -> Option<CredentialsWish> {
    let mut wish = None;
    dialog(context, &format!("Credentials for {device}"), |ui| {
        let mut about = "They are kept on the device, encrypted, for you only. Outpost's server \
                         never has them, and nobody can read them again."
            .to_owned();
        if stored {
            about.push_str(" They replace those you have stored there.");
        }
        ui.label(RichText::new(about).size(theme::SMALL).color(theme::DIMMED));
        let user = field(ui, "User name", &mut form.user, false);
        if !std::mem::replace(&mut form.begun, true) {
            user.request_focus();
        }
        field(ui, "Password", &mut form.password, true);
        field(ui, "Domain (optional)", &mut form.domain, false);
        let (enter, escape) = ui.input(|i| (i.key_pressed(Key::Enter), i.key_pressed(Key::Escape)));
        ui.allocate_ui_with_layout(
            vec2(DIALOG, 36.0),
            Layout::right_to_left(Align::Center),
            |ui| {
                let ready = form.is_ready();
                let store = ui.add_enabled_ui(ready, |ui| wide(ui, "Store", true)).inner;
                if ready && (store || enter) {
                    wish = Some(CredentialsWish::Store);
                }
                if wide(ui, "Cancel", false) || escape {
                    wish = Some(CredentialsWish::Cancel);
                }
            },
        );
    });
    if wish.is_some() {
        // It remembers what was typed, to undo it.
        context.data_mut(egui::util::IdTypeMap::remove_by_type::<TextEditState>);
    }
    wish
}
