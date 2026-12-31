// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The tray of a Linux desktop, where it has one. There is no picture to draw
//! and no window: the desktop is told on its bus what the icon is and what its
//! menu says, and shows both itself.

use std::{
    collections::HashMap,
    process,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        mpsc::{self, RecvTimeoutError, Sender},
    },
    time::Duration,
};

use wire::{SessionStatus, TrayState};
use zbus::{Connection, ObjectPath, OwnedVariant, Variant, block_on, interface};

use crate::{
    News, Shown,
    icon::picture,
    listen,
    menu::{Choice, Entry, clock, entries, name},
    open,
    session::follow,
};

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const ITEM: &str = "org.kde.StatusNotifierItem";
const ITEM_PATH: &str = "/StatusNotifierItem";
const MENU: &str = "com.canonical.dbusmenu";
const MENU_PATH: &str = "/Menu";
/// How often it is looked whether the desktop has a tray now.
const LOOK_EVERY: Duration = Duration::from_secs(3);

const NO_TRAY: &str = "This desktop has no tray for icons.";

/// Width, height, and four bytes a pixel: alpha, red, green and blue.
type Pixmap = (i32, i32, Vec<u8>);
type Properties = HashMap<String, OwnedVariant>;
type Layout = (i32, Properties, Vec<OwnedVariant>);

/// What is shown now.
#[derive(Default)]
struct Now {
    name: String,
    icon: Vec<Pixmap>,
    entries: Vec<Entry>,
    /// Another one with every other menu.
    revision: u32,
}

#[derive(Clone, Default)]
struct Shared(Arc<Mutex<Now>>);

impl Shared {
    fn now(&self) -> MutexGuard<'_, Now> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

struct Item(Shared);

#[interface(name = "org.kde.StatusNotifierItem")]
impl Item {
    #[zbus(property)]
    fn category(&self) -> &str {
        "ApplicationStatus"
    }

    #[zbus(property)]
    fn id(&self) -> &str {
        "outpost-tray"
    }

    #[zbus(property)]
    fn title(&self) -> String {
        self.0.now().name.clone()
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "Active"
    }

    #[zbus(property)]
    fn window_id(&self) -> i32 {
        0
    }

    #[zbus(property)]
    fn icon_name(&self) -> &str {
        ""
    }

    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<Pixmap> {
        self.0.now().icon.clone()
    }

    #[zbus(property)]
    fn tool_tip(&self) -> (String, Vec<Pixmap>, String, String) {
        let now = self.0.now();
        (String::new(), Vec::new(), now.name.clone(), String::new())
    }

    /// A click shows the menu, too.
    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn menu(&self) -> ObjectPath<'static> {
        ObjectPath::from_static_str_unchecked(MENU_PATH)
    }

    fn activate(&self, _x: i32, _y: i32) {}

    fn secondary_activate(&self, _x: i32, _y: i32) {}

    fn context_menu(&self, _x: i32, _y: i32) {}

    fn scroll(&self, _delta: i32, _orientation: &str) {}
}

struct Menu {
    shared: Shared,
    chosen: Sender<News>,
}

fn property<'a>(value: impl Into<Variant<'a>>) -> Option<OwnedVariant> {
    value.into().try_into_owned().ok()
}

/// What an entry looks like. Entries are numbered from 1.
fn properties(entry: &Entry) -> Properties {
    // An underscore is before the key to press.
    let plain = |text: &str| text.replace('_', "__");
    let all = match entry {
        Entry::Line => vec![("type", property("separator"))],
        Entry::Heading(text) => vec![
            ("label", property(plain(text))),
            ("enabled", property(false)),
        ],
        Entry::Text(text) => vec![
            ("label", property(format!("    {}", plain(text)))),
            ("enabled", property(false)),
        ],
        Entry::Choice(text, _) => vec![("label", property(plain(text)))],
    };
    all.into_iter()
        .filter_map(|(name, value)| Some((name.to_owned(), value?)))
        .collect()
}

impl Menu {
    fn numbered(&self) -> Vec<(i32, Properties)> {
        let now = self.shared.now();
        (1..).zip(now.entries.iter().map(properties)).collect()
    }

    fn event(&self, id: i32, what: &str) {
        if what != "clicked" {
            return;
        }
        let at = usize::try_from(id).ok().and_then(|id| id.checked_sub(1));
        let entry = at.and_then(|at| self.shared.now().entries.get(at).cloned());
        if let Some(Entry::Choice(_, choice)) = entry {
            let _ = self.chosen.send(News::Chosen(choice));
        }
    }
}

#[interface(name = "com.canonical.dbusmenu")]
impl Menu {
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "normal"
    }

    #[zbus(property)]
    fn text_direction(&self) -> &str {
        "ltr"
    }

    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        Vec::new()
    }

    fn get_layout(&self, parent: i32, depth: i32, _names: Vec<String>) -> (u32, Layout) {
        let revision = self.shared.now().revision;
        let all = self.numbered();
        let layout = if parent == 0 {
            let children = all.into_iter().filter(|_| depth != 0);
            let children = children.filter_map(|(id, properties)| {
                property((id, properties, Vec::<OwnedVariant>::new()))
            });
            let own = property("submenu").map(|v| ("children-display".to_owned(), v));
            (0, own.into_iter().collect(), children.collect())
        } else {
            let own = all.into_iter().find(|(id, _)| *id == parent);
            let own = own.map(|(_, properties)| properties).unwrap_or_default();
            (parent, own, Vec::new())
        };
        (revision, layout)
    }

    fn get_group_properties(&self, ids: Vec<i32>, _names: Vec<String>) -> Vec<(i32, Properties)> {
        let mut all = self.numbered();
        all.retain(|(id, _)| ids.is_empty() || ids.contains(id));
        all
    }

    fn get_property(&self, id: i32, name: &str) -> zbus::fdo::Result<OwnedVariant> {
        let own = self.numbered().into_iter().find(|(i, _)| *i == id);
        own.and_then(|(_, mut properties)| properties.remove(name))
            .ok_or_else(|| zbus::fdo::Error::InvalidArgs("there is no such property".into()))
    }

    #[zbus(name = "Event")]
    fn on_event(&self, id: i32, what: &str, _data: OwnedVariant, _at: u32) {
        self.event(id, what);
    }

    fn event_group(&self, events: Vec<(i32, String, OwnedVariant, u32)>) -> Vec<i32> {
        for (id, what, ..) in events {
            self.event(id, &what);
        }
        Vec::new()
    }

    fn about_to_show(&self, _id: i32) -> bool {
        false
    }

    fn about_to_show_group(&self, _ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        (Vec::new(), Vec::new())
    }
}

pub fn run() -> Result<(), String> {
    let (tell, news) = mpsc::channel();
    let to = tell.clone();
    listen(move |n| {
        let _ = to.send(n);
    });
    let to = tell.clone();
    let ender = follow(move |s| {
        let _ = to.send(News::Session(s));
    });
    let shared = Shared::default();
    let mut tray = Tray {
        shared: shared.clone(),
        bus: None,
        chosen: tell,
        state: TrayState::default(),
        session: None,
        watcher: None,
        shown: Shown::default(),
    };
    loop {
        match news.recv_timeout(LOOK_EVERY) {
            Ok(News::State(state)) => {
                tray.state = *state;
                tray.update();
                tray.look();
            }
            Ok(News::Session(session)) => {
                tray.session = session;
                tray.update();
            }
            Ok(News::Chosen(Choice::Open(address))) => open(&address),
            Ok(News::Chosen(Choice::EndSession)) => ender.end(),
            Err(RecvTimeoutError::Timeout) => tray.look(),
            // The desktop takes the icon away with whoever had it.
            Ok(News::End) | Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
}

struct Tray {
    shared: Shared,
    /// Once there is something to show.
    bus: Option<(Connection, String)>,
    chosen: Sender<News>,
    state: TrayState,
    session: Option<SessionStatus>,
    /// The one the icon was given to last.
    watcher: Option<String>,
    shown: Shown,
}

impl Tray {
    fn update(&mut self) {
        let Some(shows) = &self.state.shows else {
            return;
        };
        let icon = picture(&shows.icon).map(|p| {
            let rgba = p.rgba.as_chunks().0.iter();
            let argb = rgba.flat_map(|&[r, g, b, a]| [a, r, g, b]).collect();
            let side = |n: u32| i32::try_from(n).unwrap_or(0);
            (side(p.width), side(p.height), argb)
        });
        let entries = entries(&self.state, self.session.as_ref(), clock);
        let mut now = self.shared.now();
        let icon: Vec<Pixmap> = icon.into_iter().collect();
        let (is_new_icon, is_new_name) = (now.icon != icon, now.name != name(shows));
        let is_new_menu = now.entries != entries;
        now.icon = icon;
        now.name = name(shows).to_owned();
        now.entries = entries;
        now.revision += u32::from(is_new_menu);
        let revision = now.revision;
        drop(now);
        if is_new_icon {
            self.signal(ITEM_PATH, ITEM, "NewIcon", &());
        }
        if is_new_name {
            self.signal(ITEM_PATH, ITEM, "NewTitle", &());
            self.signal(ITEM_PATH, ITEM, "NewToolTip", &());
        }
        if is_new_menu {
            self.signal(MENU_PATH, MENU, "LayoutUpdated", &(revision, 0i32));
        }
    }

    fn signal<B>(&self, path: &str, interface: &str, name: &str, body: &B)
    where
        B: serde::Serialize + zbus::DynamicType,
    {
        if let Some((bus, _)) = &self.bus {
            // Nobody has to listen.
            let _ = block_on(bus.emit_signal(None::<&str>, path, interface, name, body));
        }
    }

    /// Gives the icon to the desktop's tray, if it has another one now.
    fn look(&mut self) {
        if self.state.shows.is_none() {
            return;
        }
        match self.register() {
            Ok(true) => self.shown.tell(None),
            Ok(false) => self.shown.tell(Some(NO_TRAY)),
            Err(e) => {
                self.bus = None;
                self.watcher = None;
                self.shown.tell(Some(&format!(
                    "This desktop cannot be asked for its tray: {e}."
                )));
            }
        }
    }

    /// Whether the desktop shows it.
    fn register(&mut self) -> zbus::Result<bool> {
        if self.bus.is_none() {
            let own = format!("{ITEM}-{}-1", process::id());
            let menu = Menu {
                shared: self.shared.clone(),
                chosen: self.chosen.clone(),
            };
            let bus = zbus::connection::Builder::session()
                .serve_at(ITEM_PATH, Item(self.shared.clone()))
                .serve_at(MENU_PATH, menu)
                .name(own.clone())
                .build();
            self.bus = Some((block_on(bus)?, own));
        }
        let Some((bus, own)) = &self.bus else {
            return Ok(false);
        };
        block_on(async {
            const BUS: &str = "org.freedesktop.DBus";
            let asked = bus.call_method(
                Some(BUS),
                "/org/freedesktop/DBus",
                Some(BUS),
                "GetNameOwner",
                &WATCHER,
            );
            let owner: String = match asked.await {
                Ok(answer) => answer.body().deserialize()?,
                // Nobody has it.
                Err(zbus::Error::FDO(e)) if matches!(*e, zbus::fdo::Error::NameHasNoOwner(_)) => {
                    self.watcher = None;
                    return Ok(false);
                }
                Err(e) => return Err(e),
            };
            if self.watcher.as_ref() != Some(&owner) {
                let to = Some(WATCHER);
                bus.call_method(to, WATCHER_PATH, to, "RegisterStatusNotifierItem", own)
                    .await?;
                self.watcher = Some(owner);
            }
            // One that collects icons and shows them nowhere.
            let has_host = bus
                .call_method(
                    Some(WATCHER),
                    WATCHER_PATH,
                    Some("org.freedesktop.DBus.Properties"),
                    "Get",
                    &(WATCHER, "IsStatusNotifierHostRegistered"),
                )
                .await;
            let has_host = has_host.and_then(|a| a.body().deserialize::<OwnedVariant>());
            Ok(has_host.is_ok_and(|v| bool::try_from(v).unwrap_or(true)))
        })
    }
}
