// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The clipboard of a Wayland desktop through its portal, for a program without
//! windows, once somebody has allowed that.

use std::{
    fs::File,
    io::{Read as _, Write as _},
    os::fd::OwnedFd,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        mpsc::{self, Receiver, Sender, TryRecvError},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use portal::Clipboard as Portal;

use super::{
    super::{Clipboard, Copied, Hear, MOST_PICTURE, Put},
    PNG, SECRET, TEXTS, picture, text,
};
use crate::Error;

/// How often is looked whether there is something to do.
const LOOK_EVERY: Duration = Duration::from_millis(100);
/// How long a program has to say what it copied, when somebody waits for it.
const PATIENCE: Duration = Duration::from_secs(2);

/// The one to use now: there is none before somebody has allowed it, and it is
/// another one each time.
pub type Now = Box<dyn Fn() -> Option<Portal> + Send + Sync>;

/// Listens from when there is one.
pub fn open(now: Now, hear: Hear) -> Box<dyn Clipboard> {
    let (ask, asks) = mpsc::channel();
    let now = Arc::new(now);
    let desk = Desk {
        now: now.clone(),
        hear: Arc::new(Mutex::new(hear)),
        ours: None,
    };
    let thread = thread::spawn(move || desk.run(&asks));
    Box::new(Listening {
        now,
        ask: Some(ask),
        thread: Some(thread),
    })
}

struct Listening {
    now: Arc<Now>,
    /// Is closed to end it.
    ask: Option<Sender<Put>>,
    thread: Option<JoinHandle<()>>,
}

impl Clipboard for Listening {
    fn put(&self, what: Put) {
        if let Some(ask) = &self.ask {
            let _ = ask.send(what);
        }
    }

    fn read(&self) -> Result<Option<Copied>, Error> {
        let Some(portal) = (self.now)() else {
            return Ok(None);
        };
        // It says no to forms that there are none of.
        let Some(from) = TEXTS.iter().find_map(|form| portal.read(form).ok()) else {
            return Ok(None);
        };
        let (say, said) = mpsc::channel();
        read(from, move |data| {
            let _ = say.send(text(data));
        });
        said.recv_timeout(PATIENCE)
            .map_err(|_| Error("whoever copied something does not say what".into()))
    }
}

impl Drop for Listening {
    fn drop(&mut self) {
        drop(self.ask.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Desk {
    now: Arc<Now>,
    hear: Arc<Mutex<Hear>>,
    /// What we put there.
    ours: Option<Arc<Put>>,
}

fn held(hear: &Mutex<Hear>) -> MutexGuard<'_, Hear> {
    hear.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Desk {
    fn run(mut self, asks: &Receiver<Put>) {
        // One that ends is looked for anew.
        loop {
            let put = match asks.recv_timeout(LOOK_EVERY) {
                Ok(put) => Some(put),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            };
            if let Some(put) = put {
                self.ours = Some(Arc::new(put));
            }
            let Some(portal) = (self.now)() else { continue };
            let (changes, wishes) = match (portal.changes(), portal.wishes()) {
                (Ok(changes), Ok(wishes)) => (changes, wishes),
                (Err(e), _) | (_, Err(e)) => {
                    (held(&self.hear))(Copied::Failed(e.to_string()));
                    return;
                }
            };
            if self.ours.is_some() {
                self.offer(&portal);
            }
            loop {
                match asks.recv_timeout(LOOK_EVERY) {
                    Ok(put) => {
                        self.ours = Some(Arc::new(put));
                        self.offer(&portal);
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
                // Only what is there now is of interest.
                let mut last = None;
                let over = loop {
                    match changes.try_recv() {
                        Ok(change) => last = Some(change),
                        Err(TryRecvError::Empty) => break false,
                        Err(TryRecvError::Disconnected) => break true,
                    }
                };
                if let Some(forms) = last.and_then(Portal::forms) {
                    self.ours = None;
                    self.copied(&portal, &forms);
                }
                while let Ok((_, form, time)) = wishes.try_recv() {
                    self.paste(&portal, &form, time);
                }
                if over || (self.now)().is_none_or(|now| !now.is_same(&portal)) {
                    self.ours = None;
                    break;
                }
            }
        }
    }

    fn offer(&self, portal: &Portal) {
        let forms: &[&str] = match self.ours.as_deref() {
            Some(Put::Text(_)) => &TEXTS,
            Some(Put::Picture(_)) => &[PNG],
            None => return,
        };
        if let Err(e) = portal.offer(forms) {
            (held(&self.hear))(Copied::Failed(e.to_string()));
        }
    }

    /// Somebody copied something that there is in these forms.
    fn copied(&self, portal: &Portal, forms: &[String]) {
        let has = |form: &str| forms.iter().any(|f| f == form);
        if has(SECRET) {
            return;
        }
        let form = TEXTS.iter().find(|t| has(t)).copied();
        let Some(form) = form.or_else(|| has(PNG).then_some(PNG)) else {
            return;
        };
        let from = match portal.read(form) {
            Ok(from) => from,
            Err(e) => return tracing::warn!(error = %e, "the clipboard cannot be read"),
        };
        let hear = self.hear.clone();
        read(from, move |data| {
            let copied = if form == PNG {
                picture(data)
            } else {
                text(data)
            };
            if let Some(copied) = copied {
                (held(&hear))(copied);
            }
        });
    }

    /// Somebody pastes what is ours.
    fn paste(&self, portal: &Portal, form: &str, time: u32) {
        let ours = self.ours.clone().filter(|ours| match **ours {
            Put::Text(_) => TEXTS.contains(&form),
            Put::Picture(_) => form == PNG,
        });
        let Some(ours) = ours else {
            return portal.wrote(time, false);
        };
        let to = match portal.write(time) {
            Ok(to) => to,
            Err(e) => {
                tracing::warn!(error = %e, "the clipboard cannot be written");
                return portal.wrote(time, false);
            }
        };
        let portal = portal.clone();
        // On a thread of its own: the other program takes as long as it does.
        thread::spawn(move || {
            let mut to = File::from(to);
            let done = match &*ours {
                Put::Text(text) => to.write_all(text.replace("\r\n", "\n").as_bytes()),
                Put::Picture(png) => to.write_all(png),
            };
            drop(to);
            portal.wrote(time, done.is_ok());
        });
    }
}

fn read(from: OwnedFd, then: impl FnOnce(Vec<u8>) + Send + 'static) {
    thread::spawn(move || {
        let mut data = Vec::new();
        let most = u64::try_from(MOST_PICTURE).unwrap_or(u64::MAX) + 1;
        match File::from(from).take(most).read_to_end(&mut data) {
            Ok(_) => then(data),
            Err(e) => tracing::warn!(error = %e, "the clipboard cannot be read"),
        }
    });
}
