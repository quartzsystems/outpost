// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The toolbar of a session's first window with its panels, and the small bar of a window that has one monitor.

use ::capture::Shared;
use egui::{Context, RichText, TextureId, Ui};
use wire::remote::{
    Abilities, Can, CredentialsState, Display, LogonSession, LogonSessions, Quality, Switch,
    SwitchState,
};

use super::{
    capture,
    credentials::{self, CredentialsWish},
    files,
    icons::Icon,
    information::{self, Facts},
    parts::{
        Button, CARD, Card, Does, Strip, card, choice, entry, heading, percent, small, strip, tile,
    },
    sound::{self, SoundWish},
    theme,
};
use crate::{
    keys::{CHORDS, Chord},
    pane::Shows,
    place::{Area, Desk, STEPS, Zoom, place},
    prints::PrintWish,
    sharing::{self, ShareWish, State},
    shots::{self, ShotWish},
    transfers::{self, FileWish},
};

/// The place of the View panel's button.
pub const VIEW: usize = 0;
const ESSENTIALS: usize = 1;
/// The File Transfer panel's.
pub const FILES: usize = 2;
const CAPTURE: usize = 3;
const SOUND: usize = 4;
/// And the Information panel's.
pub const INFORMATION: usize = 5;
const BUTTONS: [Button; 6] = [
    Button {
        icon: Icon::DeviceDesktop,
        name: "View",
    },
    Button {
        icon: Icon::Tools,
        name: "Essentials",
    },
    Button {
        icon: Icon::Transfer,
        name: "File Transfer",
    },
    Button {
        icon: Icon::Camera,
        name: "Capture",
    },
    Button {
        icon: Icon::Volume,
        name: "Sound",
    },
    Button {
        icon: Icon::InfoCircle,
        name: "Information",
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wish {
    Files(FileWish),
    Credentials(CredentialsWish),
    Shot(ShotWish),
    Sound(SoundWish),
    Share(ShareWish),
    Print(PrintWish),
    /// Open the device's page in the web UI.
    OpenPage,
    SecureAttention,
    LockScreen,
    /// Press these keys, which this computer's desktop keeps.
    Press(Chord),
    /// Type what is on this computer's clipboard.
    TypeClipboard,
    /// Restart the device, in safe mode or not.
    Restart(bool),
    /// Send nothing of this computer's mouse and keyboard, or do again.
    Suspend(bool),
    Switch(Switch, bool),
    Show(Shows),
    Quality(Quality),
    /// Show this logon session of the device.
    LogonSession(u32),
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

/// How things are, for the panels to show.
pub struct About<'a> {
    /// How large the picture is now.
    pub scale: f32,
    pub monitors: &'a [Monitor],
    pub shows: Shows,
    pub quality: Quality,
    pub sessions: &'a LogonSessions,
    pub suspended: bool,
    /// This computer's desktop keeps some keys although the device has the
    /// keyboard.
    pub keeps_keys: bool,
    /// Whoever sits here may restart the device.
    pub may_restart: bool,
    /// As the device said last.
    pub switches: &'a [SwitchState],
    /// What the device can do, and why not.
    pub abilities: &'a Abilities,
    /// The device is there.
    pub joined: bool,
    pub files: &'a transfers::State,
    pub credentials: Option<&'a CredentialsState>,
    pub sharing: &'a sharing::State,
    /// Why nothing of this computer can be shown anywhere.
    pub no_sharing: Option<&'a str>,
    pub shots: &'a shots::State,
    /// The monitor a screenshot is taken of.
    pub shot_of: u32,
    pub facts: &'a Facts,
    /// How loud the device is heard, in percent.
    pub volume: u8,
}

impl About<'_> {
    /// Why the device cannot do this, for people.
    pub fn cannot(&self, can: Can) -> Option<&str> {
        if self.joined {
            self.abilities.unavailable(can)
        } else {
            Some("The device is not there.")
        }
    }

    /// What the tile of something that is done once does now.
    fn once(&self, can: Can) -> Does<'_> {
        self.cannot(can).map_or(Does::Action, Does::Not)
    }

    /// The same for what the viewer's own mouse and keyboard would do.
    fn typed(&self, can: Can) -> Does<'_> {
        match self.once(can) {
            Does::Action if self.suspended => Does::Not("Your input is suspended."),
            does => does,
        }
    }

    /// What a switch's tile does now.
    fn does(&self, switch: Switch) -> Does<'_> {
        match self.switches.iter().find(|s| s.switch() == switch) {
            // Off for good, whatever else it says.
            _ if self.cannot(switch.can()).is_some() => {
                Does::Not(self.cannot(switch.can()).unwrap_or_default())
            }
            None => Does::Not("The device has not said whether it can."),
            Some(s) if !s.unavailable.is_empty() => Does::Not(&s.unavailable),
            Some(s) => Does::Switch(s.on),
        }
    }
}

/// Draws the toolbar; what was asked for.
pub fn show(
    context: &Context,
    strip: &mut Strip,
    view: &mut View,
    about: &About<'_>,
) -> Option<Wish> {
    let mut wish = None;
    let mut unfolded = strip.unfolded;
    let busy = |i| match i {
        VIEW => about.sharing.now.is_some(),
        ESSENTIALS => about.does(Switch::Printing) == Does::Switch(true),
        FILES => about.files.is_running(),
        CAPTURE => about.shots.is_waiting(),
        SOUND => about.does(Switch::Sound) == Does::Switch(true),
        _ => false,
    };
    let buttons: Vec<_> = (0..).zip(BUTTONS).map(|(i, b)| (b, busy(i))).collect();
    strip.show(context, &buttons, |open, ui| match open {
        VIEW => {
            heading(ui, "Select Monitors");
            wish = select(ui, about.monitors, about.shows);
            heading(ui, "Select Quality");
            wish = wish.take().or(quality(ui, about.quality));
            heading(ui, "Zoom");
            zoom(ui, view, about.scale);
            heading(ui, "Select Logon Session");
            wish = wish.take().or(logon_session(ui, about));
            wish = wish.take().or(share(ui, view, about, &mut unfolded));
        }
        ESSENTIALS => wish = essentials(ui, about, &mut unfolded),
        FILES => wish = files::panel(ui, about.files, about.cannot(Can::Files)).map(Wish::Files),
        CAPTURE => {
            let (monitors, of) = (about.monitors, about.shot_of);
            let shot = capture::panel(
                ui,
                about.shots,
                monitors,
                of,
                about.cannot(Can::Screenshots),
            );
            wish = shot.map(Wish::Shot);
        }
        SOUND => {
            let does = about.does(Switch::Sound);
            wish = sound::panel(ui, does, about.volume).map(Wish::Sound);
        }
        _ => wish = information::panel(ui, about.facts).then_some(Wish::OpenPage),
    });
    strip.unfolded = unfolded && strip.open.is_some();
    if matches!(
        wish,
        Some(
            Wish::SecureAttention
                | Wish::LockScreen
                | Wish::Press(_)
                | Wish::TypeClipboard
                | Wish::Restart(_)
                | Wish::Credentials(CredentialsWish::Prompt | CredentialsWish::Send)
                | Wish::Files(FileWish::ReceiveFiles | FileWish::ReceiveFolder)
        )
    ) {
        strip.close();
    }
    wish
}

/// A switch's name for people.
pub fn name(switch: Switch) -> &'static str {
    match switch {
        Switch::BlockInput => "Block Guest Input",
        Switch::BlankScreens => "Blank Guest Monitor",
        Switch::StayAwake => "Acquire Wake Lock",
        Switch::ShareClipboard => "Share Clipboard",
        Switch::Printing => "Activate Remote Printing",
        Switch::Sound => "Device Sound",
        Switch::Unspecified => "",
    }
}

fn essentials(ui: &mut Ui, about: &About<'_>, unfolded: &mut bool) -> Option<Wish> {
    let mut wish = None;
    ui.horizontal(|ui| {
        // One takes the place of the other: no system has both.
        let attention = about.once(Can::SecureAttention);
        let lock = about.once(Can::LockScreen);
        if attention != Does::Action && lock == Does::Action {
            if tile(ui, Icon::Lock, "Lock Screen", lock) {
                wish = Some(Wish::LockScreen);
            }
        } else if tile(ui, Icon::Keyboard, "Send Ctrl+Alt+Del", attention) {
            wish = Some(Wish::SecureAttention);
        }
        let does = about.typed(Can::TypeClipboard);
        let icon = Icon::ClipboardTypography;
        if tile(ui, icon, "Send Clipboard Keystrokes", does) {
            wish = Some(Wish::TypeClipboard);
        }
        let does = match about.cannot(Can::Restart) {
            Some(why) => Does::Not(why),
            None if about.may_restart => Does::Switch(*unfolded),
            None => Does::Not("You do not have the permission to restart devices."),
        };
        if tile(ui, Icon::Refresh, "Reboot and Reconnect", does) {
            *unfolded = !*unfolded;
        }
    });
    if *unfolded {
        let no_safe_mode = about.cannot(Can::SafeMode).unwrap_or_default();
        for (label, more, safe_mode, cannot) in [
            ("To Normal Mode", "", false, ""),
            ("To Safe Mode", "With networking, once", true, no_safe_mode),
        ] {
            if entry(ui, label, more, false, cannot) {
                wish = Some(Wish::Restart(safe_mode));
            }
        }
    }
    let credentials = credentials::tiles(
        ui,
        about.credentials,
        about.cannot(Can::StoreCredentials),
        about.typed(Can::SendCredentials),
    );
    wish = wish.or(credentials.map(Wish::Credentials));
    if about.keeps_keys {
        heading(ui, "Send Keys This Desktop Keeps");
        let cannot = match about.typed(Can::Control) {
            Does::Not(why) => why,
            _ => "",
        };
        for (label, chord) in CHORDS {
            if entry(ui, label, "", false, cannot) {
                wish = Some(Wish::Press(chord));
            }
        }
    }
    heading(ui, "Switches");
    ui.horizontal(|ui| {
        let suspended = Does::Switch(about.suspended);
        let suspended = about.cannot(Can::Control).map_or(suspended, Does::Not);
        if tile(ui, Icon::MouseOff, "Suspend My Input", suspended) {
            wish = Some(Wish::Suspend(!about.suspended));
        }
        for (switch, icon) in [
            (Switch::BlockInput, Icon::KeyboardOff),
            (Switch::BlankScreens, Icon::DeviceDesktopOff),
            (Switch::StayAwake, Icon::Coffee),
            (Switch::Printing, Icon::Printer),
            (Switch::ShareClipboard, Icon::Clipboard),
        ] {
            let does = about.does(switch);
            if tile(ui, icon, name(switch), does) {
                wish = Some(Wish::Switch(switch, does == Does::Switch(false)));
            }
        }
    });
    wish
}

fn quality(ui: &mut Ui, now: Quality) -> Option<Wish> {
    let all = [
        (Quality::Low, "Low"),
        (Quality::Medium, "Medium"),
        (Quality::High, "High"),
        (Quality::Automatic, "Auto"),
    ];
    let mut wish = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (quality, label) in all {
            if choice(ui, label, quality == now) && quality != now {
                wish = Some(Wish::Quality(quality));
            }
        }
    });
    wish
}

/// Whose session it is, and how it stands.
fn described(session: &LogonSession) -> (&str, &'static str) {
    let user = if session.user.is_empty() {
        "Nobody signed in"
    } else {
        &session.user
    };
    let how = match (session.console, session.active) {
        (true, true) => "Console, active",
        (true, false) => "Console",
        (false, true) => "Remote Desktop Services, active",
        (false, false) => "Disconnected",
    };
    (user, how)
}

fn logon_session(ui: &mut Ui, about: &About<'_>) -> Option<Wish> {
    let sessions = about.sessions;
    let none = about.cannot(Can::LogonSessions).unwrap_or_default();
    let mut wish = None;
    for session in &sessions.sessions {
        let (user, how) = described(session);
        let shown = session.id == sessions.shown;
        let cannot = match session.unavailable.as_str() {
            "" if !shown => none,
            why => why,
        };
        if entry(ui, user, how, shown, cannot) && !shown {
            wish = Some(Wish::LogonSession(session.id));
        }
    }
    wish
}

/// Shows something of this computer at the device, which is chosen below, and
/// changes this window.
fn share(ui: &mut Ui, view: &mut View, about: &About<'_>, unfolded: &mut bool) -> Option<Wish> {
    let State { offers, now } = about.sharing;
    heading(ui, "More");
    let does = match about.no_sharing.or_else(|| about.cannot(Can::ShowScreen)) {
        Some(why) => Does::Not(why),
        None => Does::Switch(now.is_some() || *unfolded),
    };
    let mut wish = None;
    ui.horizontal(|ui| {
        if tile(ui, Icon::ScreenShare, "Share My Desktop", does) {
            if now.is_some() {
                *unfolded = false;
                wish = Some(ShareWish::End);
            } else {
                *unfolded = !*unfolded;
                wish = unfolded.then_some(ShareWish::Look);
            }
        }
        let full = Does::Switch(view.full_screen);
        if tile(ui, Icon::Maximize, "Full Screen", full) {
            view.full_screen = !view.full_screen;
        }
        let statistics = Does::Switch(view.statistics);
        if tile(ui, Icon::ChartLine, "Statistics", statistics) {
            view.statistics = !view.statistics;
        }
    });
    if let Some(now) = now {
        let text = match now.what {
            Shared::Asked => "The device shows what you choose here".to_owned(),
            _ => format!("The device shows {}", now.name),
        };
        ui.label(RichText::new(text).size(theme::SMALL));
    } else if *unfolded {
        for offer in offers {
            let what = match offer.what {
                Shared::Display(_) | Shared::Asked => "",
                Shared::Window(_) => "Window",
            };
            if entry(ui, &offer.name, what, false, "") {
                *unfolded = false;
                wish = Some(ShareWish::Begin(offer.clone()));
            }
        }
    }
    wish.map(Wish::Share)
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
    // Three beside each other, also if the panel had fewer when it opened.
    let across = f32::from(u8::try_from(monitors.len() + 1).unwrap_or(3).min(3));
    let gap = ui.spacing().item_spacing.x;
    let room = ui.ctx().content_rect().width() - 40.0;
    ui.set_min_width((across * (CARD.x + gap) - gap).min(room));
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use wire::remote::Ability;

    use super::*;

    /// A device that can do everything but these.
    fn all_but(cannot: &[(Can, &str)]) -> Abilities {
        let one = |can| {
            let why = cannot.iter().find(|(c, _)| *c == can);
            Ability::new(can, why.map_or(Ok(()), |(_, why)| Err(*why)))
        };
        Abilities::default().with(Can::ALL.map(one).into())
    }

    fn able() -> Abilities {
        all_but(&[(Can::LockScreen, "It has Ctrl+Alt+Del.")])
    }

    #[test]
    fn every_panel_is_as_wide_as_it_needs_whatever_was_open_before() {
        let context = Context::default();
        theme::apply(&context).unwrap();
        let monitor = |number: usize| Monitor {
            number,
            display: Display {
                id: number as u32,
                width: 1920,
                height: 1080,
                ..Display::default()
            },
            picture: None,
            popped: false,
        };
        let monitors = [monitor(1), monitor(2)];
        let (files, sharing, shots) = Default::default();
        let (sessions, facts) = Default::default();
        let mut strip = Strip::default();
        let mut wide = |open: usize, monitors: &[Monitor]| {
            let about = About {
                scale: 1.0,
                monitors,
                shows: Shows::All,
                quality: Quality::High,
                sessions: &sessions,
                suspended: false,
                keeps_keys: false,
                may_restart: true,
                switches: &[],
                files: &files,
                abilities: &able(),
                joined: true,
                credentials: None,
                sharing: &sharing,
                no_sharing: None,
                shots: &shots,
                shot_of: 1,
                facts: &facts,
                volume: 100,
            };
            strip.pin(open);
            for _ in 0..3 {
                let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 760.0));
                let input = egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                };
                let mut drawn = context.run_ui(input, |ui| {
                    show(ui.ctx(), &mut strip, &mut View::default(), &about);
                });
                drawn.textures_delta.clear();
            }
            let id = egui::Id::unique(("panel", open));
            context.memory(|m| m.area_rect(id)).unwrap().width()
        };
        let three = 3.0 * CARD.x;
        wide(SOUND, &monitors);
        assert!(wide(VIEW, &monitors) > three);
        // The device says what monitors it has a little later.
        wide(VIEW, &[]);
        assert!(wide(VIEW, &monitors) > three);
        assert!(wide(SOUND, &monitors) < three);
        for panel in [ESSENTIALS, FILES, CAPTURE, INFORMATION] {
            let first = wide(panel, &monitors);
            wide(SOUND, &monitors);
            assert!((wide(panel, &monitors) - first).abs() < 1.0, "{panel}");
        }
    }

    /// Where `text` is written in `shape`, the last time that it is.
    fn written(shape: &egui::Shape, text: &str) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == text => {
                Some(t.visual_bounding_rect().center())
            }
            egui::Shape::Vec(all) => all.iter().rev().find_map(|s| written(s, text)),
            _ => None,
        }
    }

    #[test]
    fn what_is_shared_is_chosen_below_its_tile() {
        let context = Context::default();
        theme::apply(&context).unwrap();
        let sharing = State {
            offers: vec![::capture::Offer {
                what: Shared::Display(7),
                name: "Monitor 1".into(),
            }],
            now: None,
        };
        let (files, shots) = Default::default();
        let (sessions, facts) = Default::default();
        let mut strip = Strip::default();
        strip.pin(VIEW);
        let mut draw = |events: Vec<egui::Event>| {
            let about = About {
                scale: 1.0,
                monitors: &[],
                shows: Shows::All,
                quality: Quality::High,
                sessions: &sessions,
                suspended: false,
                keeps_keys: false,
                may_restart: true,
                switches: &[],
                files: &files,
                abilities: &able(),
                joined: true,
                credentials: None,
                sharing: &sharing,
                no_sharing: None,
                shots: &shots,
                shot_of: 1,
                facts: &facts,
                volume: 100,
            };
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 760.0));
            let input = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            let mut wish = None;
            let mut drawn = context.run_ui(input, |ui| {
                let wished = show(ui.ctx(), &mut strip, &mut View::default(), &about);
                wish = wished.or(wish.take());
            });
            drawn.textures_delta.clear();
            (wish, drawn.shapes, strip.open, strip.unfolded)
        };
        let mut click = |text: &str| {
            draw(Vec::new());
            let (_, shapes, ..) = draw(Vec::new());
            let found = shapes.iter().rev().find_map(|s| written(&s.shape, text));
            let pos = found.unwrap();
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            };
            draw(vec![egui::Event::PointerMoved(pos)]);
            draw(vec![button(true)]);
            let (wish, _, open, unfolded) = draw(vec![button(false)]);
            assert_eq!(open, Some(VIEW));
            (wish, unfolded)
        };
        let (wish, unfolded) = click("Share My Desktop");
        assert!(unfolded && matches!(wish, Some(Wish::Share(ShareWish::Look))));
        let (wish, unfolded) = click("Monitor 1");
        assert!(!unfolded);
        assert!(matches!(wish, Some(Wish::Share(ShareWish::Begin(o))) if o.name == "Monitor 1"));
    }
    /// Draws the toolbar as somebody with a mouse has it.
    struct Hand {
        context: Context,
        strip: Strip,
        view: View,
        time: f64,
        abilities: Abilities,
        switches: Vec<SwitchState>,
        keeps_keys: bool,
        wish: Option<Wish>,
    }

    impl Hand {
        fn new() -> Self {
            let context = Context::default();
            theme::apply(&context).unwrap();
            Self {
                context,
                strip: Strip::default(),
                view: View::default(),
                time: 0.0,
                abilities: able(),
                switches: Vec::new(),
                keeps_keys: false,
                wish: None,
            }
        }

        /// What is written where after `seconds` have passed.
        fn draw(
            &mut self,
            seconds: f64,
            events: Vec<egui::Event>,
        ) -> Vec<egui::epaint::ClippedShape> {
            let (sharing, files, shots) = Default::default();
            let (sessions, facts) = Default::default();
            let about = About {
                scale: 1.0,
                monitors: &[],
                shows: Shows::All,
                quality: Quality::High,
                sessions: &sessions,
                suspended: false,
                keeps_keys: self.keeps_keys,
                may_restart: true,
                switches: &self.switches,
                files: &files,
                abilities: &self.abilities,
                joined: true,
                credentials: None,
                sharing: &sharing,
                no_sharing: None,
                shots: &shots,
                shot_of: 1,
                facts: &facts,
                volume: 100,
            };
            self.time += seconds;
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 760.0));
            let input = egui::RawInput {
                screen_rect: Some(screen),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let (strip, view) = (&mut self.strip, &mut self.view);
            let wish = &mut self.wish;
            let mut drawn = self.context.run_ui(input, |ui| {
                let wished = show(ui.ctx(), strip, view, &about);
                *wish = wished.or(wish.take());
            });
            drawn.textures_delta.clear();
            drawn.shapes
        }

        fn moves(&mut self, to: egui::Pos2) -> Option<usize> {
            self.draw(0.02, vec![egui::Event::PointerMoved(to)]);
            self.draw(0.02, Vec::new());
            self.strip.open
        }

        fn button(&mut self, pos: egui::Pos2, pressed: bool) {
            let button = egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            };
            self.draw(0.02, vec![button]);
        }
    }

    /// The tiles of Essentials that ask something of the device at once.
    const TILES: [(Can, &str); 9] = [
        (Can::SecureAttention, "Send Ctrl+Alt+Del"),
        (Can::TypeClipboard, "Send Clipboard Keystrokes"),
        (Can::StoreCredentials, "Prompt For Storage"),
        (Can::Control, "Suspend My Input"),
        (Can::BlockInput, "Block Guest Input"),
        (Can::BlankScreens, "Blank Guest Monitor"),
        (Can::StayAwake, "Acquire Wake Lock"),
        (Can::Print, "Activate Remote Printing"),
        (Can::ShareClipboard, "Share Clipboard"),
    ];

    impl Hand {
        /// Points at a tile of Essentials.
        fn point(&mut self, label: &str) -> egui::Pos2 {
            self.strip.pin(ESSENTIALS);
            self.draw(0.02, Vec::new());
            let shapes = self.draw(0.02, Vec::new());
            let found = shapes.iter().rev().find_map(|s| written(&s.shape, label));
            let at = found.unwrap_or_else(|| panic!("there is no {label}"));
            // From elsewhere: after a click nothing is told until it moves.
            self.moves(at + egui::vec2(3.0, 3.0));
            self.moves(at);
            at
        }

        /// Clicks on a tile of Essentials; what came of it.
        fn click(&mut self, label: &str) -> Option<Wish> {
            let at = self.point(label);
            self.wish = None;
            self.button(at, true);
            self.button(at, false);
            self.wish.take()
        }
    }

    #[test]
    fn every_tile_works_or_does_nothing_and_says_why() {
        let mut hand = Hand::new();
        // It says that all of them are there, whatever its list says.
        let every = [
            Switch::BlockInput,
            Switch::BlankScreens,
            Switch::StayAwake,
            Switch::ShareClipboard,
            Switch::Printing,
        ];
        hand.switches = every
            .map(|switch| SwitchState {
                switch: switch.into(),
                ..SwitchState::default()
            })
            .into();
        for (can, label) in TILES {
            hand.abilities = able();
            assert!(hand.click(label).is_some(), "{label}");
            hand.abilities = all_but(&[(can, "Not here.")]);
            // The one that would take its place is not there either.
            if can == Can::SecureAttention {
                let none = [(can, "Not here."), (Can::LockScreen, "Nor this.")];
                hand.abilities = all_but(&none);
            }
            // Long enough for its reason to appear beside the pointer.
            hand.point(label);
            hand.draw(2.0, Vec::new());
            let shapes = hand.draw(0.1, Vec::new());
            let why = shapes.iter().find_map(|s| written(&s.shape, "Not here."));
            assert!(why.is_some(), "{label} does not say why");
            assert_eq!(hand.click(label), None, "{label}");
        }
    }

    #[test]
    fn a_device_without_ctrl_alt_del_has_its_screen_locked() {
        let mut hand = Hand::new();
        hand.abilities = all_but(&[(Can::SecureAttention, "A Mac has none.")]);
        assert_eq!(hand.click("Lock Screen"), Some(Wish::LockScreen));
    }

    #[test]
    fn keys_that_the_desktop_keeps_are_sent_from_here() {
        let mut hand = Hand::new();
        hand.keeps_keys = true;
        let (label, chord) = CHORDS[0];
        assert_eq!(hand.click(label), Some(Wish::Press(chord)));
        hand.abilities = all_but(&[(Can::Control, "It is only shown.")]);
        assert_eq!(hand.click(label), None);
    }

    /// The middle of an icon of the toolbar.
    fn icon(i: usize) -> egui::Pos2 {
        egui::pos2(640.0 - 115.0 + 46.0 * i as f32, 20.0)
    }

    #[test]
    fn the_pointer_opens_and_closes_every_panel() {
        let mut hand = Hand::new();
        let picture = egui::pos2(60.0, 600.0);
        assert_eq!(hand.moves(picture), None);
        for panel in [VIEW, ESSENTIALS, FILES, CAPTURE, SOUND, INFORMATION] {
            assert_eq!(hand.moves(icon(panel)), Some(panel));
        }
        // From the icon over the gap to the panel, where it may stay.
        hand.moves(egui::pos2(640.0, 42.0));
        hand.draw(0.2, Vec::new());
        assert_eq!(hand.moves(egui::pos2(640.0, 80.0)), Some(INFORMATION));
        hand.draw(5.0, Vec::new());
        assert_eq!(hand.strip.open, Some(INFORMATION));
        assert_eq!(hand.moves(picture), Some(INFORMATION), "not at once");
        hand.draw(0.4, Vec::new());
        assert_eq!(hand.strip.open, None);

        hand.moves(icon(SOUND));
        hand.button(icon(SOUND), true);
        hand.button(icon(SOUND), false);
        hand.moves(picture);
        hand.draw(5.0, Vec::new());
        assert_eq!(hand.strip.open, Some(SOUND), "it is pinned");
        hand.strip.close();

        // Whoever drags something on the picture comes by here.
        hand.button(picture, true);
        assert_eq!(hand.moves(icon(VIEW)), None);
        hand.button(icon(VIEW), false);
        assert_eq!(hand.moves(icon(VIEW)), Some(VIEW));
    }

    #[test]
    fn what_changes_the_window_is_beside_what_shares_it() {
        let mut hand = Hand::new();
        hand.strip.pin(VIEW);
        hand.draw(0.0, Vec::new());
        let shapes = hand.draw(0.0, Vec::new());
        let at = |text: &str| {
            let found = shapes.iter().rev().find_map(|s| written(&s.shape, text));
            found.unwrap()
        };
        let row = ["Share My Desktop", "Full Screen", "Statistics"].map(at);
        assert!(row[0].x < row[1].x && row[1].x < row[2].x);
        // Less than a tile is high, whether a label has one line or two.
        assert!(row.iter().all(|r| (r.y - row[0].y).abs() < 20.0), "{row:?}");
        hand.moves(row[1]);
        hand.button(row[1], true);
        hand.button(row[1], false);
        assert!(hand.view.full_screen && !hand.view.statistics);
    }
}
