// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The screens of a Linux desktop. An X server lets every program see them; a
//! Wayland desktop shows those that somebody allowed, see [`Cast`].

mod board;
mod cast;
mod chosen;
mod lit;
mod memory;
pub mod panel;
mod pipewire;
mod pod;
mod server;
mod x11;

use std::env;

pub use self::{
    board::Board,
    cast::{Cast, Seen, Spot},
    chosen::Chosen,
    lit::Lit,
    pipewire::is_there as has_pipewire,
};
use self::{server::Server, x11::Screen};
use crate::{Display, Error, Offer, Shared, Source};

/// Why nothing can be seen here, whoever asks.
fn hidden() -> Option<&'static str> {
    let set = |name: &str| env::var_os(name).is_some_and(|v| !v.is_empty());
    if set("WAYLAND_DISPLAY") {
        Some("A Wayland desktop does not let programs see its screens.")
    } else if set("DISPLAY") {
        None
    } else {
        Some("There is no desktop here.")
    }
}

fn server() -> Result<Server, Error> {
    match hidden() {
        Some(why) => Err(Error::Failed(why.into())),
        None => Server::open(),
    }
}

/// The displays of the desktop that `DISPLAY` names.
pub fn displays() -> Result<Vec<Display>, Error> {
    server()?.displays()
}

/// Opens a display; 0 is the primary one.
pub fn open(display: u32) -> Result<Box<dyn Source>, Error> {
    let server = server()?;
    let display = server.display(display)?;
    Ok(Box::new(Screen::of_display(server, display, false)?))
}

/// Without memory that the server writes into, whatever there is.
pub fn open_plain(display: &Display) -> Result<Box<dyn Source>, Error> {
    let screen = Screen::of_display(server()?, display.clone(), false)?;
    Ok(Box::new(screen.plain()))
}

/// Why nothing of this computer can be shared, for people.
pub fn cannot_share() -> Option<&'static str> {
    match hidden() {
        Some(_) if asks() && has_pipewire().is_ok() => None,
        Some(_) if asks() => Some("PipeWire is not installed on this computer."),
        why => why,
    }
}

/// Whether the desktop itself has people choose what they share.
fn asks() -> bool {
    env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
}

/// All that can be shared: the displays, then the windows from front to back,
/// without those of this very program.
pub fn offers() -> Result<Vec<Offer>, Error> {
    if asks() {
        portal::can_ask().map_err(Error::Failed)?;
        return Ok(vec![Offer {
            what: Shared::Asked,
            name: "Choose a monitor or a window".into(),
        }]);
    }
    let server = server()?;
    let displays = server.displays()?;
    let mut offers: Vec<Offer> = (1..)
        .zip(&displays)
        .map(|(number, d)| Offer {
            what: Shared::Display(d.id),
            name: format!("Monitor {number}: {} × {}", d.width, d.height),
        })
        .collect();
    offers.extend(server.windows());
    Ok(offers)
}

/// Opens it, with the cursor in its pictures. If it changes its size,
/// [`Error::Lost`] says that it is to be opened again.
pub fn open_shared(what: Shared) -> Result<Box<dyn Source>, Error> {
    let server = server()?;
    let screen = match what {
        Shared::Asked => return Err(Error::Failed("nobody was asked".into())),
        Shared::Display(id) => {
            let display = server.display(id);
            let display =
                display.map_err(|_| Error::Failed("the monitor is not there any more".into()))?;
            Screen::of_display(server, display, true)?
        }
        Shared::Window(window) => Screen::of_window(server, window)?,
    };
    Ok(Box::new(screen))
}
