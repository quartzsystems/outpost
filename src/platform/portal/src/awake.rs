// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Keeping a device awake, asked of whoever would send it to sleep: the login
//! manager, and the desktop itself. Each of them takes it back when this
//! process is gone.

use zbus::{Connection, OwnedFd, block_on};

use crate::{Error, Part};

const WHO: &str = "Outpost";
const WHY: &str = "Somebody uses this device through remote desktop";
/// GNOME's numbers for going to sleep and for being idle.
const SLEEP_AND_IDLE: u32 = 4 | 8;

/// The device stays awake, and its screen on, for as long as this is there.
pub struct Awake {
    /// The login manager's, until they are closed.
    _held: Vec<OwnedFd>,
    /// What the desktop holds it to.
    _bus: Option<Connection>,
}

impl Awake {
    /// Fails if nobody can be asked.
    pub fn new() -> Result<Self, Error> {
        let mut refused = Error("nobody here sends it to sleep".into());
        let mut held = Vec::new();
        // One by one: whoever may not hold off sleep may still say that the
        // device is not idle.
        for what in ["idle", "sleep"] {
            match hold(what) {
                Ok(fd) => held.push(fd),
                Err(e) => refused = e,
            }
        }
        let bus = block_on(Connection::session()).ok();
        let bus = bus.filter(|bus| tell(bus).is_ok());
        if held.is_empty() && bus.is_none() {
            return Err(refused);
        }
        Ok(Self {
            _held: held,
            _bus: bus,
        })
    }
}

fn hold(what: &str) -> Result<OwnedFd, Error> {
    Part::on(
        &block_on(Connection::system())?,
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )?
    .call("Inhibit", &(what, WHO, WHY, "block"))
}

fn tell(bus: &Connection) -> Result<u32, Error> {
    let gnome = Part::on(
        bus,
        "org.gnome.SessionManager",
        "/org/gnome/SessionManager",
        "org.gnome.SessionManager",
    )?;
    let told = gnome.call("Inhibit", &(WHO, 0u32, WHY, SLEEP_AND_IDLE));
    if told.is_ok() {
        return told;
    }
    Part::on(
        bus,
        "org.freedesktop.ScreenSaver",
        "/org/freedesktop/ScreenSaver",
        "org.freedesktop.ScreenSaver",
    )?
    .call("Inhibit", &(WHO, WHY))
}
