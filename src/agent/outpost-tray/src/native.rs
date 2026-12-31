// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The tray of Windows' taskbar, and the menu bar of a Mac.

use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

use tray_icon::{
    Icon, TrayIcon, TrayIconBuilder,
    menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem},
};
use winit::{
    application::ApplicationHandler,
    event::{StartCause, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    window::WindowId,
};
use wire::{SessionStatus, TrayState};

use crate::{
    News, Shown,
    icon::picture,
    listen,
    menu::{Choice, Entry, clock, entries, name},
    open,
    session::{Ender, follow},
};

/// How often it is looked whether the icon is there yet.
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// The taskbar may start later than this does.
const TASKBAR_LIMIT: Duration = Duration::from_secs(60);
/// Windows shows no more of a tooltip.
const TOOLTIP_CHARS: usize = 127;

pub fn run() -> Result<(), String> {
    let mut events = EventLoop::<News>::with_user_event();
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS as _};
        events.with_activation_policy(ActivationPolicy::Accessory);
    }
    let events = events.build().map_err(|e| e.to_string())?;
    let to = events.create_proxy();
    listen(move |news| {
        let _ = to.send_event(news);
    });
    let to = events.create_proxy();
    let ender = follow(move |s| {
        let _ = to.send_event(News::Session(s));
    });
    let mut tray = Tray {
        ender,
        proxy: events.create_proxy(),
        state: TrayState::default(),
        session: None,
        icon: None,
        shown_entries: Vec::new(),
        shown: Shown::default(),
        since: Instant::now(),
    };
    events.run_app(&mut tray).map_err(|e| e.to_string())
}

struct Tray {
    ender: Ender,
    proxy: winit::event_loop::EventLoopProxy<News>,
    state: TrayState,
    session: Option<SessionStatus>,
    icon: Option<TrayIcon>,
    /// Those of its menu now.
    shown_entries: Vec<Entry>,
    shown: Shown,
    since: Instant,
}

/// What is not meant as a key to press.
fn plain(text: &str) -> String {
    text.replace('&', "&&")
}

impl Tray {
    /// The menu, and what each of its entries does.
    fn menu(&self) -> Result<Menu, tray_icon::menu::Error> {
        let menu = Menu::new();
        let mut choices: HashMap<MenuId, Choice> = HashMap::new();
        for entry in &self.shown_entries {
            match entry {
                Entry::Line => menu.append(&PredefinedMenuItem::separator())?,
                Entry::Heading(text) => menu.append(&MenuItem::new(plain(text), false, None))?,
                // Beneath its heading.
                Entry::Text(text) => {
                    menu.append(&MenuItem::new(format!("    {}", plain(text)), false, None))?;
                }
                Entry::Choice(text, choice) => {
                    let item = MenuItem::new(plain(text), true, None);
                    choices.insert(item.id().clone(), choice.clone());
                    menu.append(&item)?;
                }
            }
        }
        let proxy = self.proxy.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            if let Some(choice) = choices.get(&event.id) {
                let _ = proxy.send_event(News::Chosen(choice.clone()));
            }
        })));
        Ok(menu)
    }

    /// Shows what there is to show now, as far as it is another.
    fn update(&mut self, is_new_state: bool) -> Result<(), String> {
        let Some(shows) = &self.state.shows else {
            return Ok(());
        };
        let text = |e: &dyn std::fmt::Display| e.to_string();
        let tooltip: String = name(shows).chars().take(TOOLTIP_CHARS).collect();
        let entries = entries(&self.state, self.session.as_ref(), clock);
        let is_new_menu = self.shown_entries != entries;
        self.shown_entries = entries;
        let icon = || {
            let p = picture(&shows.icon).ok_or("there is no icon")?;
            Icon::from_rgba(p.rgba, p.width, p.height).map_err(|e| e.to_string())
        };
        match &self.icon {
            None => {
                let tray = TrayIconBuilder::new()
                    .with_icon(icon()?)
                    .with_tooltip(tooltip)
                    .with_menu(Box::new(self.menu().map_err(|e| text(&e))?))
                    .with_menu_on_left_click(true)
                    .build();
                self.icon = Some(tray.map_err(|e| text(&e))?);
            }
            Some(tray) => {
                if is_new_state {
                    tray.set_icon(Some(icon()?)).map_err(|e| text(&e))?;
                    tray.set_tooltip(Some(tooltip)).map_err(|e| text(&e))?;
                }
                if is_new_menu {
                    tray.set_menu(Some(Box::new(self.menu().map_err(|e| text(&e))?)));
                }
            }
        }
        Ok(())
    }

    fn updated(&mut self, is_new_state: bool) {
        if let Err(e) = self.update(is_new_state) {
            self.shown
                .tell(Some(&format!("The icon cannot be shown: {e}.")));
        }
    }

    /// Whether it is there, as the system says.
    fn look(&mut self, events: &ActiveEventLoop) {
        let Some(icon) = &self.icon else { return };
        if icon.rect().is_some() {
            self.shown.tell(None);
            events.set_control_flow(ControlFlow::Wait);
            return;
        }
        if self.since.elapsed() > TASKBAR_LIMIT {
            self.shown
                .tell(Some("There is no taskbar in this session."));
        }
        events.set_control_flow(ControlFlow::WaitUntil(Instant::now() + LOOK_EVERY));
    }
}

impl ApplicationHandler<News> for Tray {
    fn new_events(&mut self, events: &ActiveEventLoop, cause: StartCause) {
        if let StartCause::ResumeTimeReached { .. } = cause {
            self.look(events);
        }
    }

    fn resumed(&mut self, _: &ActiveEventLoop) {}

    fn user_event(&mut self, events: &ActiveEventLoop, news: News) {
        match news {
            News::State(state) => {
                self.state = *state;
                self.updated(true);
                self.look(events);
            }
            News::Session(session) => {
                self.session = session;
                self.updated(false);
            }
            News::Chosen(Choice::Open(address)) => open(&address),
            News::Chosen(Choice::EndSession) => self.ender.end(),
            News::End => {
                // Taken away, and not left until the mouse is over it.
                self.icon = None;
                events.exit();
            }
        }
    }

    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
}
