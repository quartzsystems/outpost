// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The screens of a Mac. macOS shows them to a program only once somebody has
//! allowed that, under Screen Recording in System Settings.

#![allow(unsafe_code)]

mod app;
mod ask;
mod board;
mod cover;
mod cursor;
mod older;
pub mod panel;
mod places;
mod sound;
mod stream;

use std::{
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant},
};

use block2::RcBlock;
use objc2::{AnyThread, rc::Retained};
use objc2_core_graphics::{CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};
use objc2_foundation::{NSArray, NSError, NSProcessInfo};
use objc2_screen_capture_kit::{
    SCContentFilter, SCDisplay, SCRunningApplication, SCShareableContent, SCWindow,
};

pub use self::{
    app::run_app,
    ask::ask,
    board::Board,
    cover::{Cover, brightest, can_cover},
    places::{Place, displays, places},
    sound::Sound,
};
use self::{cursor::Pointer, places::place_of, stream::Pictures};
use crate::{Change, Display, Error, Offer, Shared, Source};

/// The system asks other programs for what there is, and may take its time.
const PATIENCE: Duration = Duration::from_secs(10);
/// How often it is looked whether the display is still the same.
const LOOK_EVERY: Duration = Duration::from_millis(500);
/// Movements of the pointer are noticed this often.
const POINT_EVERY: Duration = Duration::from_millis(8);

/// Whether this program may see the screen. Asks nobody.
pub fn may_see() -> bool {
    CGPreflightScreenCaptureAccess()
}

/// Has the system put this program into its list, and ask, once ever, whoever is
/// there. Whether it may see the screen already.
pub fn ask_to_see() -> bool {
    CGRequestScreenCaptureAccess()
}

fn said(error: *mut NSError) -> String {
    // SAFETY: what a completion handler is given is live while that runs, or
    // is null.
    match unsafe { error.as_ref() } {
        Some(e) => e.localizedDescription().to_string(),
        None => "the system does not say why".into(),
    }
}

/// Something of the system's that is handed from its thread to ours.
struct Handed<T>(T);

// SAFETY: only used for objects that say what there was at one moment and are
// never changed, and only one thread has them at a time.
unsafe impl<T> Send for Handed<T> {}

/// All that this program could capture now.
fn content() -> Result<Retained<SCShareableContent>, Error> {
    if !may_see() {
        return Err(Error::Failed(
            "Screen Recording is not allowed on this Mac".into(),
        ));
    }
    let (tell, told) = mpsc::channel();
    let done = RcBlock::new(move |content: *mut SCShareableContent, e: *mut NSError| {
        // SAFETY: as in `said`; it is kept from here on.
        let content = unsafe { Retained::retain(content) };
        let _ = tell.send(content.map(Handed).ok_or_else(|| said(e)));
    });
    // SAFETY: the block takes what the system gives it, on any thread.
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            true, true, &done,
        );
    }
    match told.recv_timeout(PATIENCE) {
        Ok(Ok(Handed(content))) => Ok(content),
        Ok(Err(e)) => Err(Error::Failed(e)),
        Err(_) => Err(Error::Failed("the system does not answer".into())),
    }
}

fn display_of(content: &SCShareableContent, id: u32) -> Result<Retained<SCDisplay>, Error> {
    // SAFETY: only reads what the system has written down.
    let mut all = unsafe { content.displays() }.into_iter();
    // SAFETY: as above.
    all.find(|d| unsafe { d.displayID() } == id)
        .ok_or_else(|| Error::Lost("there is no such display any more".into()))
}

/// The program that a process runs, if we may know.
fn program(process: i32) -> Option<PathBuf> {
    use objc2_app_kit::NSRunningApplication;
    let app = NSRunningApplication::runningApplicationWithProcessIdentifier(process)?;
    let path = app.executableURL()?.path()?;
    Some(path.to_string().into())
}

/// Whether it is this very program, in whatever process.
fn is_ours(app: &SCRunningApplication) -> bool {
    // SAFETY: only reads a number.
    let process = unsafe { app.processID() };
    let ours = std::env::current_exe().ok();
    process.cast_unsigned() == std::process::id() || ours.is_some() && program(process) == ours
}

/// Opens a display; 0 is the primary one.
pub fn open(display: u32) -> Result<Box<dyn Source>, Error> {
    let place = place_of(display)?;
    let found = content().and_then(|c| display_of(&c, place.raw));
    let started = found.and_then(|on| {
        let none = NSArray::new();
        // SAFETY: a display of the system's, and no windows.
        let filter = unsafe {
            SCContentFilter::initWithDisplay_excludingWindows(SCContentFilter::alloc(), &on, &none)
        };
        Pictures::start(&filter, (place.display.width, place.display.height), false)
    });
    let stream = match started {
        Ok(stream) => Way::New(stream),
        // At the login window only since 14.4.
        Err(e) if is_older_than(14, 4) => {
            tracing::debug!(error = %e, "the screen is captured in the older way");
            Way::Older(older::Stream::start(&place)?)
        }
        Err(e) => return Err(e),
    };
    Ok(Box::new(Screen {
        stream,
        looked: Instant::now(),
        pointer: Pointer::new(place.scale),
        place,
    }))
}

fn is_older_than(major: isize, minor: isize) -> bool {
    let version = NSProcessInfo::processInfo().operatingSystemVersion();
    (version.majorVersion, version.minorVersion) < (major, minor)
}

enum Way {
    New(Pictures),
    Older(older::Stream),
}

struct Screen {
    stream: Way,
    place: Place,
    looked: Instant,
    pointer: Pointer,
}

impl Source for Screen {
    fn name(&self) -> &'static str {
        match self.stream {
            Way::New(_) => "ScreenCaptureKit",
            Way::Older(_) => "Core Graphics",
        }
    }

    fn size(&self) -> (u32, u32) {
        (self.place.display.width, self.place.display.height)
    }

    fn next(&mut self, wait: Duration) -> Result<Change, Error> {
        let until = Instant::now() + wait;
        loop {
            if self.looked.elapsed() > LOOK_EVERY {
                self.looked = Instant::now();
                if place_of(self.place.display.id)?.display != self.place.display {
                    return Err(Error::Lost("it has another size or place".into()));
                }
            }
            let left = until.saturating_duration_since(Instant::now());
            let frames = match &self.stream {
                Way::New(stream) => stream.frames(),
                Way::Older(stream) => stream.frames(),
            };
            let picture = frames.next(left.min(POINT_EVERY))?;
            let (cursor, shape) = self.pointer.look(&self.place);
            if picture.is_some() || cursor.is_some() || shape.is_some() || left.is_zero() {
                return Ok(Change {
                    picture,
                    cursor,
                    shape,
                });
            }
        }
    }
}

/// Why nothing of this computer can be shared, for people.
pub fn cannot_share() -> Option<&'static str> {
    // Whoever wants to share is asked then.
    None
}

/// All that can be shared: the displays, then the windows from front to back,
/// without those of this very program.
pub fn offers() -> Result<Vec<Offer>, Error> {
    if !may_see() && !ask_to_see() {
        return Err(Error::Failed(
            "allow it for Outpost Viewer in System Settings, under Privacy & Security, \
             Screen Recording, and start it again"
                .into(),
        ));
    }
    let content = content()?;
    let mut offers: Vec<Offer> = (1..)
        .zip(displays()?)
        .map(|(number, d): (u32, Display)| Offer {
            what: Shared::Display(d.id),
            name: format!("Monitor {number}: {} × {}", d.width, d.height),
        })
        .collect();
    // SAFETY: only reads what the system has written down.
    let windows = unsafe { content.windows() };
    offers.extend(windows.iter().filter_map(|w| window_offer(&w)));
    Ok(offers)
}

fn window_offer(window: &SCWindow) -> Option<Offer> {
    // SAFETY: only reads what the system has written down.
    let (layer, title, app, id) = unsafe {
        (
            window.windowLayer(),
            window.title()?.to_string(),
            window.owningApplication()?,
            window.windowID(),
        )
    };
    // Menus, the Dock and the like are on others.
    if layer != 0 || title.trim().is_empty() || is_ours(&app) {
        return None;
    }
    // SAFETY: as above.
    let of = unsafe { app.applicationName() }.to_string();
    Some(Offer {
        what: Shared::Window(isize::try_from(id).ok()?),
        name: if of.is_empty() || title.contains(&of) {
            title
        } else {
            format!("{title} – {of}")
        },
    })
}

/// Opens it, with the cursor in its pictures. If it changes its size,
/// [`Error::Lost`] says that it is to be opened again.
pub fn open_shared(what: Shared) -> Result<Box<dyn Source>, Error> {
    let content = content()?;
    let gone = |what: &str| Error::Failed(format!("the {what} is not there any more"));
    match what {
        Shared::Asked => Err(Error::Failed("nobody was asked".into())),
        Shared::Display(id) => {
            let place = place_of(id).map_err(|_| gone("monitor"))?;
            let on = display_of(&content, place.raw).map_err(|_| gone("monitor"))?;
            // SAFETY: only reads what the system has written down.
            let all = unsafe { content.applications() };
            let ours: Vec<_> = all.iter().filter(|a| is_ours(a)).collect();
            let (ours, none) = (NSArray::from_retained_slice(&ours), NSArray::new());
            // SAFETY: a display and applications of the system's.
            let filter = unsafe {
                SCContentFilter::initWithDisplay_excludingApplications_exceptingWindows(
                    SCContentFilter::alloc(),
                    &on,
                    &ours,
                    &none,
                )
            };
            let size = (place.display.width, place.display.height);
            Ok(Box::new(Showing {
                stream: Pictures::start(&filter, size, true)?,
                size,
                now: Box::new(move || {
                    let now = place_of(id).ok()?.display;
                    Some((now.width, now.height))
                }),
                looked: Instant::now(),
            }))
        }
        Shared::Window(id) => {
            let id = u32::try_from(id).map_err(|_| gone("window"))?;
            // SAFETY: only reads what the system has written down.
            let mut all = unsafe { content.windows() }.into_iter();
            // SAFETY: as above.
            let window = all.find(|w| unsafe { w.windowID() } == id);
            let window = window.ok_or_else(|| gone("window"))?;
            // SAFETY: a window of the system's.
            let (filter, scale) = unsafe {
                let filter = SCContentFilter::initWithDesktopIndependentWindow(
                    SCContentFilter::alloc(),
                    &window,
                );
                (filter, places::scale_at(window.frame()))
            };
            let size = places::window_size(id, scale).ok_or_else(|| gone("window"))?;
            Ok(Box::new(Showing {
                stream: Pictures::start(&filter, size, true)?,
                size,
                now: Box::new(move || places::window_size(id, scale)),
                looked: Instant::now(),
            }))
        }
    }
}

/// Something shared, with the cursor in it.
struct Showing {
    stream: Pictures,
    size: (u32, u32),
    /// Its size now; `None` when it is gone.
    now: Box<dyn Fn() -> Option<(u32, u32)>>,
    looked: Instant,
}

impl Source for Showing {
    fn name(&self) -> &'static str {
        "ScreenCaptureKit"
    }

    fn size(&self) -> (u32, u32) {
        self.size
    }

    fn next(&mut self, wait: Duration) -> Result<Change, Error> {
        if self.looked.elapsed() > LOOK_EVERY {
            self.looked = Instant::now();
            match (self.now)() {
                None => return Err(Error::Failed("it was closed".into())),
                Some(size) if size != self.size => {
                    return Err(Error::Lost("it has another size".into()));
                }
                Some(_) => {}
            }
        }
        Ok(Change {
            picture: self.stream.frames().next(wait)?,
            ..Change::default()
        })
    }
}
