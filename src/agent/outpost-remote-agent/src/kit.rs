// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What a helper works with.

use std::{
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::Duration,
};

use capture::{Bitmap, Change, Device, Display, Error, Source, panel::Card, pattern::Pattern};
use input::{
    Input, Recorder,
    below::Below,
    clipboard::{self, Clipboard, Hear},
    sign_in::{self, Prompts},
};
use video::{Encoder, Plain, Settings};
use wire::remote::{Abilities, Ability, Can, Codec};

/// The device's screen, encoders and input. What it makes stays on the thread
/// it is made on.
pub trait Kit: Send + Sync {
    /// Whom to tell what happens by itself.
    fn begin(&self, _tell: Tell) {}
    /// Why no display can ever be shown here, for people. Asks nobody at the
    /// device.
    fn cannot_show(&self) -> Option<String> {
        self.displays().err().map(|e| e.to_string())
    }
    /// Whether somebody at the device is asked before anything is shown.
    fn asks(&self) -> bool {
        false
    }
    /// Asked for often: a display that is gone or changed is noticed by this.
    fn displays(&self) -> Result<Vec<Display>, Error>;
    /// What it means that there are none.
    fn missing(&self) -> Missing {
        Missing::Unclear
    }
    /// Opens a display by its id.
    fn open(&self, display: u32) -> Result<Box<dyn Source>, Error>;
    /// The best encoder there is for pictures on this adapter, or in memory,
    /// except those that failed before, by their names.
    fn encoder(
        &self,
        settings: Settings,
        device: Option<&Device>,
        software: bool,
        failed: &[String],
    ) -> Result<Box<dyn Encoder>, video::Error>;
    /// Whether this can be done here; if not, why, for people. Asked for all of
    /// [`HELPERS`], whenever a viewer is there anew.
    fn can(&self, what: Can) -> Result<(), String>;
    /// What of the technician's own screen it can decode. It may take a while.
    fn decodes(&self) -> Vec<Codec> {
        decoded_here()
    }
    fn input(&self) -> Box<dyn Input + Send>;
    /// Locks the screen, where keys do that, see `Stage::lock_is_keys`.
    fn lock_screen(&self) -> Result<(), String> {
        Err("this device has nothing for it".into())
    }
    /// Covers the displays for whoever is in front of them, for as long as
    /// what this gives is there. `lost` is told if that ends before.
    fn cover(&self, lost: Lost) -> Result<Box<dyn Send>, String>;
    /// Keeps the device awake for as long as what this gives is there.
    fn stay_awake(&self) -> Result<Box<dyn Send>, String>;
    /// Listens to the device's clipboard for as long as what this gives is
    /// there.
    fn clipboard(&self, hear: Hear) -> Result<Box<dyn Clipboard>, String>;
    /// Listens to what it plays, on the thread that asks.
    fn listen(&self) -> Result<Box<dyn sound::Source>, String> {
        Err("there is no sound output".into())
    }
    /// Opens a window on the device that shows what it is given, for as long as
    /// what this gives is there. `closed` is told if somebody there closes it.
    fn board(&self, _title: &str, _closed: Closed) -> Result<Box<dyn Board>, String> {
        Err("this device cannot show it".into())
    }
    /// Shows whoever is at the device a small window above all others, for as
    /// long as what this gives is there.
    fn panel(&self, _card: Card, _pressed: Pressed) -> Result<Box<dyn Showing>, String> {
        Err("this device cannot show it".into())
    }
    /// Whether the program with the icon in the tray is told who is connected.
    fn meets(&self) -> bool {
        false
    }
    /// Knows where on the screen somebody signs in.
    fn prompts(&self) -> Box<dyn Prompts>;
    /// Where files go that are dropped at this pixel of the desktop. It may
    /// take a while.
    fn below(&self, _x: i32, _y: i32) -> Below {
        Below::Nowhere
    }
}

/// What depends on the logon session a helper is in. The rest is the
/// service's to know, see [`crate::Stage::can`].
pub const HELPERS: [Can; 13] = [
    Can::Control,
    Can::TypeClipboard,
    Can::SendCredentials,
    Can::BlockInput,
    Can::BlankScreens,
    Can::StayAwake,
    Can::ShareClipboard,
    Can::ClipboardPictures,
    Can::Sound,
    Can::DropTargets,
    Can::ShowScreen,
    Can::Screenshots,
    Can::H264,
];

fn decoded_here() -> Vec<Codec> {
    let h264 = video::decoder(video::Codec::H264, 1280, 720, None, false).is_ok();
    let h264 = h264.then_some(Codec::H264);
    h264.into_iter().chain([Codec::Tiles]).collect()
}

/// What a helper with this kit can do.
pub fn listed(kit: &dyn Kit) -> Vec<Ability> {
    HELPERS.map(|c| Ability::new(c, kit.can(c))).into()
}

/// A helper's part of what the device can do.
pub fn abilities(kit: &dyn Kit) -> Abilities {
    Abilities {
        codecs: kit.decodes().into_iter().map(Into::into).collect(),
        list: listed(kit),
        ..Abilities::default()
    }
}

/// Why there are no displays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Missing {
    /// The desktop may just be changing hands: what is shown goes on.
    Unclear,
    /// They are about to be there.
    Soon,
    /// Nothing can be shown for now.
    Now,
    /// Somebody at the device is being asked whether they allow it.
    Asked,
    /// There will be none any more.
    Over,
}

/// What a kit says by itself.
pub enum Told {
    /// Something else can be done now than before.
    Changed,
    /// To be remembered for this logon session, see `RestoreToken`.
    Token(String),
}

pub type Tell = Box<dyn Fn(Told) + Send>;

/// Is told the reason, for people.
pub type Lost = Box<dyn FnOnce(String) + Send>;
pub type Closed = Box<dyn FnOnce() + Send>;

/// Is told which of its buttons somebody pressed.
pub type Pressed = Box<dyn FnMut(usize) + Send>;

/// A small window, see [`Kit::panel`].
pub trait Showing: Send {
    /// Whether something else is to be on top of it.
    fn rest(&self, rests: bool);
}

/// A window that shows pictures.
pub trait Board {
    fn show(&self, picture: Arc<Bitmap>);
}

/// The displays of a device without any, to be changed at will.
#[derive(Clone, Default)]
pub struct Desk(Arc<Mutex<Vec<Display>>>);

impl Desk {
    /// Displays of these sizes beside each other, the first one the primary.
    pub fn of(sizes: &[(u32, u32)]) -> Self {
        let mut x = 0;
        let displays = (1..).zip(sizes).map(|(id, &(width, height))| {
            let display = Display {
                id,
                name: format!("Pretend {id}"),
                x,
                y: 0,
                width,
                height,
                primary: id == 1,
            };
            x += width.cast_signed();
            display
        });
        Self(Arc::new(Mutex::new(displays.collect())))
    }

    pub fn displays(&self) -> MutexGuard<'_, Vec<Display>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn find(&self, id: u32) -> Result<Display, Error> {
        let found = self.displays().iter().find(|d| d.id == id).cloned();
        found.ok_or_else(|| Error::Lost("there is no such display".into()))
    }
}

/// What a device without any has been switched to.
#[derive(Clone, Default)]
pub struct Held(Arc<Mutex<Holds>>);

#[derive(Default)]
pub struct Holds {
    pub awake: bool,
    /// Whom to tell that the cover is gone.
    pub cover: Option<Lost>,
    /// What it cannot do, and why.
    pub cannot: Vec<(Can, String)>,
    /// How long it takes to find out what it can do.
    pub finds_out_in: Duration,
    /// The window that shows the technician's screen.
    pub board: Option<Seen>,
    /// What whoever is at the device is shown.
    pub panels: Vec<OnPanel>,
    /// What the screen asks somebody who signs in.
    pub asks: Arc<Mutex<sign_in::Asks>>,
    /// What is at a pixel of the desktop.
    pub below: Option<Under>,
    /// Why nothing can be shown, and what that means.
    pub missing: Option<(Missing, String)>,
}

pub type Under = Arc<dyn Fn(i32, i32) -> Below + Send + Sync>;

/// What a window shows that nobody sees.
pub struct Seen {
    pub title: String,
    /// How many there were, and the last of them.
    pub pictures: u64,
    pub last: Option<Arc<Bitmap>>,
    /// Closes it, as somebody at the device would.
    pub close: Option<Closed>,
}

/// A small window that nobody sees.
#[derive(Clone)]
pub struct OnPanel {
    pub card: Card,
    pub rests: bool,
    number: u64,
    pressed: Arc<Mutex<Pressed>>,
}

impl OnPanel {
    /// Presses one of its buttons, as somebody at the device would.
    pub fn press(&self, button: usize) {
        (self.pressed.lock().unwrap_or_else(|p| p.into_inner()))(button);
    }
}

struct UnseenPanel(Held, u64);

impl Showing for UnseenPanel {
    fn rest(&self, rests: bool) {
        for panel in &mut self.0.get().panels {
            if panel.number == self.1 {
                panel.rests = rests;
            }
        }
    }
}

impl Drop for UnseenPanel {
    fn drop(&mut self) {
        self.0.get().panels.retain(|p| p.number != self.1);
    }
}

struct Unseen {
    held: Held,
    _until: Box<dyn Send>,
}

impl Board for Unseen {
    fn show(&self, picture: Arc<Bitmap>) {
        if let Some(seen) = &mut self.held.get().board {
            seen.pictures += 1;
            seen.last = Some(picture);
        }
    }
}

impl Held {
    pub fn get(&self) -> MutexGuard<'_, Holds> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Until this is dropped, which `undoes` it.
    fn until_dropped(&self, undoes: impl Fn(&mut Holds) + Send + 'static) -> Box<dyn Send> {
        struct Guard<F: Fn(&mut Holds)>(Held, F);
        impl<F: Fn(&mut Holds)> Drop for Guard<F> {
            fn drop(&mut self) {
                (self.1)(&mut self.0.get());
            }
        }
        Box::new(Guard(self.clone(), undoes))
    }
}

/// A device without a screen: a moving picture on each display that is not
/// encoded, and input that is written down.
#[derive(Clone, Default)]
pub struct Pretend {
    pub desk: Desk,
    pub input: Recorder,
    pub held: Held,
    pub clipboard: clipboard::Pretend,
    pub sound: sound::Pretend,
    /// As a system that has none.
    pub has_no_encoder: bool,
}

impl Kit for Pretend {
    fn displays(&self) -> Result<Vec<Display>, Error> {
        match &self.held.get().missing {
            Some((_, why)) => Err(Error::Failed(why.clone())),
            None => Ok(self.desk.displays().clone()),
        }
    }

    fn missing(&self) -> Missing {
        let held = self.held.get();
        held.missing.as_ref().map_or(Missing::Unclear, |m| m.0)
    }

    fn open(&self, display: u32) -> Result<Box<dyn Source>, Error> {
        let display = self.desk.find(display)?;
        Ok(Box::new(Moving {
            pattern: Pattern::new(display.width, display.height),
            desk: self.desk.clone(),
            display,
        }))
    }

    fn encoder(
        &self,
        settings: Settings,
        _device: Option<&Device>,
        _software: bool,
        _failed: &[String],
    ) -> Result<Box<dyn Encoder>, video::Error> {
        if self.has_no_encoder {
            return Err(video::Error("this device has none".into()));
        }
        Ok(Box::new(Plain::new(settings.width, settings.height)))
    }

    fn can(&self, what: Can) -> Result<(), String> {
        if what == Can::H264 && self.has_no_encoder {
            return Err("this device has none".into());
        }
        let held = self.held.get();
        let why = held.cannot.iter().find(|(can, _)| *can == what);
        why.map_or(Ok(()), |(_, why)| Err(why.clone()))
    }

    fn decodes(&self) -> Vec<Codec> {
        let takes = self.held.get().finds_out_in;
        thread::sleep(takes);
        decoded_here()
    }

    fn input(&self) -> Box<dyn Input + Send> {
        Box::new(self.input.clone())
    }

    fn cover(&self, lost: Lost) -> Result<Box<dyn Send>, String> {
        self.held.get().cover = Some(lost);
        Ok(self.held.until_dropped(|h| h.cover = None))
    }

    fn stay_awake(&self) -> Result<Box<dyn Send>, String> {
        self.held.get().awake = true;
        Ok(self.held.until_dropped(|h| h.awake = false))
    }

    fn clipboard(&self, hear: Hear) -> Result<Box<dyn Clipboard>, String> {
        Ok(self.clipboard.open(hear))
    }

    fn listen(&self) -> Result<Box<dyn sound::Source>, String> {
        Ok(self.sound.listen())
    }

    fn board(&self, title: &str, closed: Closed) -> Result<Box<dyn Board>, String> {
        self.held.get().board = Some(Seen {
            title: title.to_owned(),
            pictures: 0,
            last: None,
            close: Some(closed),
        });
        Ok(Box::new(Unseen {
            held: self.held.clone(),
            _until: self.held.until_dropped(|h| h.board = None),
        }))
    }

    fn panel(&self, card: Card, pressed: Pressed) -> Result<Box<dyn Showing>, String> {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let number = COUNT.fetch_add(1, Ordering::Relaxed);
        self.held.get().panels.push(OnPanel {
            card,
            rests: false,
            number,
            pressed: Arc::new(Mutex::new(pressed)),
        });
        Ok(Box::new(UnseenPanel(self.held.clone(), number)))
    }

    fn below(&self, x: i32, y: i32) -> Below {
        // Not held while it is asked: it may take its time.
        let below = self.held.get().below.clone();
        below.map_or(Below::Nowhere, |below| below(x, y))
    }

    fn prompts(&self) -> Box<dyn Prompts> {
        Box::new(sign_in::Pretend {
            input: self.input.clone(),
            asks: self.held.get().asks.clone(),
        })
    }
}

/// The pattern on one of the desk's displays, for as long as that is as it was.
struct Moving {
    pattern: Pattern,
    desk: Desk,
    display: Display,
}

impl Source for Moving {
    fn name(&self) -> &'static str {
        self.pattern.name()
    }

    fn size(&self) -> (u32, u32) {
        self.pattern.size()
    }

    fn next(&mut self, wait: Duration) -> Result<Change, Error> {
        if self.desk.find(self.display.id)? != self.display {
            return Err(Error::Lost("it is another one now".into()));
        }
        self.pattern.next(wait)
    }
}
