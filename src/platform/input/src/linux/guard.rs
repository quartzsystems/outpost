// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Has the device's own mice and keyboards do nothing: each is grabbed, which
//! takes it away from the pointer and the keyboard that programs know. What is
//! typed in a session comes from devices of the server's own. The server takes
//! the grabs back as soon as this connection ends, however it does.

use std::{
    collections::BTreeSet,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use x11rb::{
    connection::Connection,
    errors::ReplyError,
    protocol::{
        xinput::{
            self, ConnectionExt as _, Device, DeviceId, DeviceType, EventMask, GrabOwner,
            XIEventMask,
        },
        xproto::{GrabMode, GrabStatus},
    },
    rust_connection::RustConnection,
};

use crate::Error;

/// How often it is looked whether there is another device, or an end to it.
const LOOK_EVERY: Duration = Duration::from_millis(50);

pub struct Guard {
    over: Arc<AtomicBool>,
    /// None is grabbed any more, although nobody ended it.
    lifted: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

fn failed(e: impl std::fmt::Display) -> Error {
    Error(format!("the display does not block them: {e}"))
}

impl Guard {
    pub fn new() -> Result<Self, Error> {
        let [over, lifted]: [Arc<AtomicBool>; 2] = Default::default();
        let (say, said) = mpsc::channel();
        let (ends, tells) = (Arc::clone(&over), Arc::clone(&lifted));
        let thread = thread::spawn(move || {
            let begun = begin(true);
            let holds = match begun {
                Ok(holds) => {
                    let _ = say.send(Ok(()));
                    holds
                }
                Err(e) => {
                    let _ = say.send(Err(e));
                    return;
                }
            };
            let ended = hold(holds, &ends);
            if let Err(e) = ended {
                tracing::warn!(error = %e, "the device's own mouse and keyboard work again");
            }
            tells.store(true, Ordering::Relaxed);
        });
        let guard = Self {
            over,
            lifted,
            thread: Some(thread),
        };
        said.recv().map_err(failed)??;
        Ok(guard)
    }

    pub fn is_lifted(&self) -> bool {
        self.lifted.load(Ordering::Relaxed)
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.over.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Whether the server tells its devices apart, so that some can be held.
pub fn can_block() -> Result<(), Error> {
    begin(false).map(|_| ())
}

struct Holds {
    server: RustConnection,
    root: u32,
    held: BTreeSet<DeviceId>,
}

/// Knows the devices, and takes them if it is to.
fn begin(takes: bool) -> Result<Holds, Error> {
    let (server, screen) = x11rb::connect(None).map_err(failed)?;
    let root = server.setup().roots[screen].root;
    let version = server.xinput_xi_query_version(2, 2).map_err(failed)?;
    version.reply().map_err(failed)?;
    // Before looking at them, so that none is missed.
    let news = EventMask {
        deviceid: u16::from(bool::from(Device::ALL)),
        mask: vec![XIEventMask::HIERARCHY],
    };
    server
        .xinput_xi_select_events(root, &[news])
        .map_err(failed)?
        .check()
        .map_err(failed)?;
    let mut holds = Holds {
        server,
        root,
        held: BTreeSet::new(),
    };
    if takes && let Err(name) = holds.grab().map_err(failed)? {
        return Err(failed(format!("{name} is somebody else's now")));
    }
    Ok(holds)
}

impl Holds {
    /// Takes those that it does not have yet. Which one could not be had.
    fn grab(&mut self) -> Result<Result<(), String>, ReplyError> {
        let all = self.server.xinput_xi_query_device(Device::ALL)?.reply()?;
        let there: BTreeSet<DeviceId> = all.infos.iter().map(|info| info.deviceid).collect();
        self.held.retain(|id| there.contains(id));
        let mut missing = Ok(());
        for info in all.infos {
            let own = matches!(
                info.type_,
                DeviceType::SLAVE_POINTER | DeviceType::SLAVE_KEYBOARD | DeviceType::FLOATING_SLAVE
            );
            // The server's own, which sessions type with.
            let name = String::from_utf8_lossy(&info.name).into_owned();
            if !own || !info.enabled || name.contains("XTEST") || self.held.contains(&info.deviceid)
            {
                continue;
            }
            let nothing = [0u32];
            let grab = self.server.xinput_xi_grab_device(
                self.root,
                x11rb::CURRENT_TIME,
                x11rb::NONE,
                info.deviceid,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
                GrabOwner::NO_OWNER,
                &nothing,
            )?;
            if grab.reply()?.status == GrabStatus::SUCCESS {
                self.held.insert(info.deviceid);
            } else {
                missing = Err(name);
            }
        }
        Ok(missing)
    }
}

/// Until it is over, with what is plugged in meanwhile.
fn hold(mut holds: Holds, over: &AtomicBool) -> Result<(), Error> {
    let mut again = false;
    while !over.load(Ordering::Relaxed) {
        let mut news = again;
        while let Some(event) = holds.server.poll_for_event().map_err(failed)? {
            if let x11rb::protocol::Event::XinputHierarchy(event) = event {
                // Its own grabs are among the news.
                let more =
                    xinput::HierarchyMask::SLAVE_ADDED | xinput::HierarchyMask::DEVICE_ENABLED;
                news |= u32::from(event.flags) & u32::from(more) != 0;
            }
        }
        if news {
            again = holds.grab().map_err(failed)?.is_err();
        }
        thread::sleep(LOOK_EVERY);
    }
    Ok(())
}
