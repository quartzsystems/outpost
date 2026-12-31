// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What the menu says, whatever shows it.

use wire::{Communicator, SessionStatus, TrayState};

/// Longer lines are broken: a menu is as wide as its longest.
const LINE: usize = 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    /// Begins a part.
    Heading(String),
    Text(String),
    Line,
    Choice(String, Choice),
}

/// What can be chosen. There is nothing else that the menu does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    Open(String),
    EndSession,
}

/// The name of the icon.
pub fn name(shows: &Communicator) -> &str {
    match shows.name.as_str() {
        "" => "Outpost",
        name => name,
    }
}

/// The menu from top to bottom. `clock` says when something was.
pub fn entries(
    state: &TrayState,
    session: Option<&SessionStatus>,
    clock: impl Fn(i64) -> String,
) -> Vec<Entry> {
    let Some(shows) = &state.shows else {
        return Vec::new();
    };
    let mut all = Vec::new();
    text(&mut all, name(shows), true);
    let mut part = |entries: Vec<Entry>| {
        if !entries.is_empty() {
            all.push(Entry::Line);
            all.extend(entries);
        }
    };
    if shows.about {
        part(about(state, shows));
    }
    if !shows.contact.is_empty() {
        let mut lines = vec![Entry::Heading("Contact".into())];
        for line in shows.contact.lines() {
            text(&mut lines, line, false);
        }
        part(lines);
    }
    let links = shows.links.iter();
    part(
        links
            .map(|l| Entry::Choice(l.label.clone(), Choice::Open(l.url.clone())))
            .collect(),
    );
    let mut status = Vec::new();
    if shows.session_status {
        status.push(Entry::Heading("Remote Session".into()));
        let said = match session {
            None => "Nobody is connected".into(),
            Some(s) => format!("{} is connected since {}", s.who, clock(s.since)),
        };
        text(&mut status, &said, false);
    }
    if session.is_some_and(|s| s.may_end) {
        status.push(Entry::Choice("End Session".into(), Choice::EndSession));
    }
    part(status);
    all
}

fn about(state: &TrayState, shows: &Communicator) -> Vec<Entry> {
    let mut lines = vec![Entry::Heading("About This Device".into())];
    for (what, value) in [
        ("Device name", &shows.host_name),
        ("Friendly name", &shows.friendly_name),
        ("Company", &shows.company),
        ("Site", &shows.site),
        ("Agent version", &state.agent_version),
    ] {
        if !value.is_empty() {
            text(&mut lines, &format!("{what}: {value}"), false);
        }
    }
    let connected = match state.connected {
        true => "Connected",
        false => "Not connected",
    };
    lines.push(Entry::Text(connected.into()));
    lines
}

/// Adds a text, on as many lines as it needs.
fn text(to: &mut Vec<Entry>, text: &str, is_heading: bool) {
    let mut lines: Vec<String> = vec![String::new()];
    let mut length = 0;
    for word in text.split_whitespace() {
        let letters: Vec<char> = word.chars().collect();
        for (i, piece) in letters.chunks(LINE).enumerate() {
            let is_first = length == 0;
            if !is_first && (i > 0 || length + 1 + piece.len() > LINE) {
                lines.push(String::new());
                length = 0;
            }
            let Some(line) = lines.last_mut() else { return };
            if length > 0 {
                line.push(' ');
                length += 1;
            }
            line.extend(piece);
            length += piece.len();
        }
    }
    to.extend(lines.into_iter().map(|l| match is_heading {
        true => Entry::Heading(l),
        false => Entry::Text(l),
    }));
}

/// The time of day, and the day if it is another one.
pub fn clock(at: i64) -> String {
    let zone = jiff::tz::TimeZone::system();
    let now = jiff::Timestamp::now().to_zoned_datetime(zone.clone());
    let Ok(then) = jiff::Timestamp::from_second(at) else {
        return String::new();
    };
    let then = then.to_zoned_datetime(zone);
    let form = match then.date() == now.date() {
        true => "%H:%M",
        false => "%Y-%m-%d %H:%M",
    };
    then.strftime(form).to_string()
}

#[cfg(test)]
mod tests {
    use wire::TrayLink;

    use super::*;

    fn state() -> TrayState {
        TrayState {
            shows: Some(Communicator {
                version: 3,
                tray: true,
                name: "Acme Help".into(),
                about: true,
                host_name: "PC-1".into(),
                company: "Acme".into(),
                site: "Head office".into(),
                contact: "Phone 100\n\nMonday to Friday".into(),
                links: vec![TrayLink {
                    label: "Portal".into(),
                    url: "https://help.example.com".into(),
                }],
                session_status: true,
                ..Communicator::default()
            }),
            agent_version: "1.2.3".into(),
            connected: true,
        }
    }

    fn said(entries: &[Entry]) -> Vec<String> {
        let line = |e: &Entry| match e {
            Entry::Heading(t) => format!("# {t}"),
            Entry::Text(t) => t.clone(),
            Entry::Line => "---".into(),
            Entry::Choice(t, c) => format!("[{t}] {c:?}"),
        };
        entries.iter().map(line).collect()
    }

    #[test]
    fn it_has_what_is_switched_on_and_nothing_else() {
        let clock = |at| format!("at {at}");
        let whole = said(&entries(&state(), None, clock));
        let expected = [
            "# Acme Help",
            "---",
            "# About This Device",
            "Device name: PC-1",
            "Company: Acme",
            "Site: Head office",
            "Agent version: 1.2.3",
            "Connected",
            "---",
            "# Contact",
            "Phone 100",
            "",
            "Monday to Friday",
            "---",
            "[Portal] Open(\"https://help.example.com\")",
            "---",
            "# Remote Session",
            "Nobody is connected",
        ];
        assert_eq!(whole, expected);

        let mut bare = state();
        bare.shows = bare.shows.map(|s| Communicator {
            about: false,
            contact: String::new(),
            links: Vec::new(),
            session_status: false,
            ..s
        });
        assert_eq!(said(&entries(&bare, None, clock)), ["# Acme Help"]);
        // Ending it is offered also where who is connected is not told.
        let session = SessionStatus {
            who: "A technician".into(),
            since: 7,
            may_end: true,
        };
        assert_eq!(
            said(&entries(&bare, Some(&session), clock)),
            ["# Acme Help", "---", "[End Session] EndSession"]
        );
        let shown = said(&entries(&state(), Some(&session), clock));
        assert!(shown.contains(&"A technician is connected since at 7".into()));
    }

    #[test]
    fn long_texts_take_several_lines() {
        let mut all = Vec::new();
        text(&mut all, &format!("one {} two", "x".repeat(130)), false);
        let lines = said(&all);
        assert_eq!(lines[0], "one");
        assert_eq!(lines[1], "x".repeat(60));
        assert_eq!(lines[3], format!("{} two", "x".repeat(10)));
        assert!(lines.iter().all(|l| l.chars().count() <= LINE));
    }
}
