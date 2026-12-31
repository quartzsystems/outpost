// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What somebody prints to the technician. The printer is Windows', known in
//! all logon sessions and also after a restart, so the service has it and not
//! a helper; it is taken away when this is dropped, or when the agent starts
//! the next time.

use std::{
    collections::VecDeque,
    io,
    path::Path,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use bytes::Bytes;
use session::{blob::Blob, bulk::Item, line::Line};
use wire::remote::{Can, Happened, Notice, Switch, SwitchState, What, blob_part::Kind};

use crate::{records::Records, session::Say, stage::Stage};

/// How often the printer is looked at.
const LOOK_EVERY: Duration = Duration::from_millis(250);

/// Something that was printed, as a PDF.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Printed {
    /// What it was called by who printed it.
    pub name: String,
    pub pages: u32,
    pub pdf: Vec<u8>,
}

/// A printer that is there until it is dropped.
pub trait Printer: Send {
    /// The next thing that was printed, which is nowhere else after that. An
    /// error means that the printer is gone.
    fn look(&mut self) -> io::Result<Option<Printed>>;
}

enum Do {
    Set(bool),
    /// A viewer is there, for the first time or again.
    Viewed,
    /// This one has arrived whole.
    Arrived(u32),
}

/// As the viewer is told.
struct How {
    on: bool,
    unavailable: String,
    /// Why it went off by itself or did not go on, to be said once.
    ended: String,
}

pub struct Printing {
    tell: Option<mpsc::Sender<Do>>,
    how: Arc<Mutex<How>>,
    works: Option<JoinHandle<()>>,
}

impl Printing {
    pub fn new(
        stage: Arc<dyn Stage>,
        state: &Path,
        line: Arc<Line<Say>>,
        records: Arc<Records>,
    ) -> Self {
        let how = Arc::new(Mutex::new(How {
            on: false,
            unavailable: "The device is still looking.".into(),
            ended: String::new(),
        }));
        let (tell, told) = mpsc::channel();
        let work = Work {
            stage,
            folder: state.to_owned(),
            line,
            records,
            how: how.clone(),
            printer: None,
            waiting: VecDeque::new(),
            // Another start of the agent goes on with others.
            number: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as u32),
        };
        Self {
            tell: Some(tell),
            how,
            works: Some(thread::spawn(move || work.run(&told))),
        }
    }

    fn tell(&self, what: Do) {
        if let Some(tell) = &self.tell {
            let _ = tell.send(what);
        }
    }

    pub fn set(&self, on: bool) {
        self.tell(Do::Set(on));
    }

    pub fn viewed(&self) {
        self.tell(Do::Viewed);
    }

    pub fn arrived(&self, number: u32) {
        self.tell(Do::Arrived(number));
    }

    /// Beside the helper's own switches.
    pub fn state(&self) -> SwitchState {
        let mut how = lock(&self.how);
        SwitchState {
            switch: Switch::Printing.into(),
            on: how.on,
            unavailable: how.unavailable.clone(),
            ended: std::mem::take(&mut how.ended),
        }
    }
}

impl Drop for Printing {
    /// Returns once the printer is gone.
    fn drop(&mut self) {
        self.tell = None;
        if let Some(works) = self.works.take() {
            let _ = works.join();
        }
    }
}

fn lock(how: &Mutex<How>) -> MutexGuard<'_, How> {
    how.lock().unwrap_or_else(|p| p.into_inner())
}

struct Work {
    stage: Arc<dyn Stage>,
    folder: PathBuf,
    line: Arc<Line<Say>>,
    records: Arc<Records>,
    how: Arc<Mutex<How>>,
    printer: Option<Box<dyn Printer>>,
    /// Those that the viewer does not have yet. The first is on its way.
    waiting: VecDeque<Blob>,
    number: u32,
}

impl Work {
    fn run(mut self, told: &mpsc::Receiver<Do>) {
        loop {
            let next = if self.printer.is_some() {
                told.recv_timeout(LOOK_EVERY)
            } else {
                told.recv().map_err(Into::into)
            };
            match next {
                Ok(Do::Set(on)) => self.set(on),
                Ok(Do::Viewed) => {
                    let unavailable = self.stage.can(Can::Print).err().unwrap_or_default();
                    lock(&self.how).unavailable = unavailable;
                    self.line.say(Say::Switches);
                    self.send();
                }
                Ok(Do::Arrived(number)) => {
                    if let Some(blob) = self.waiting.pop_front_if(|b| b.number == number) {
                        self.records.add(Happened {
                            what: What::Printed.into(),
                            pages: blob.pages,
                            ..Happened::default()
                        });
                        self.send();
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
            self.look();
        }
    }

    fn set(&mut self, on: bool) {
        let mut ended = String::new();
        if on && self.printer.is_none() {
            match self.stage.printer(&self.folder) {
                Ok(printer) => self.printer = Some(printer),
                Err(e) => ended = e,
            }
        } else if !on {
            self.printer = None;
        }
        self.is(ended);
    }

    /// Says how it is now, and has it recorded if that is new.
    fn is(&mut self, ended: String) {
        if !ended.is_empty() {
            tracing::warn!(reason = ended, "there is no remote printing");
        }
        let on = self.printer.is_some();
        let mut how = lock(&self.how);
        how.ended = ended;
        if std::mem::replace(&mut how.on, on) != on {
            self.records.add(Happened {
                what: What::Printing.into(),
                on: Some(on),
                ..Happened::default()
            });
        }
        drop(how);
        self.line.say(Say::Switches);
    }

    fn look(&mut self) {
        let Some(printer) = &mut self.printer else {
            return;
        };
        match printer.look() {
            Ok(None) => {}
            Ok(Some(printed)) => {
                self.number = self.number.wrapping_add(1);
                let blob = Blob {
                    kind: Kind::Printed,
                    number: self.number,
                    name: printed.name,
                    pages: printed.pages,
                    data: Bytes::from(printed.pdf),
                };
                if !blob.fits() {
                    let text = "Something that was printed is too large to be sent.".into();
                    self.line.say(Say::Now(Notice { text }.into()));
                    return;
                }
                self.waiting.push_back(blob);
                if self.waiting.len() == 1 {
                    self.send();
                }
            }
            Err(error) => {
                self.printer = None;
                self.is(format!("the printer is gone: {error}"));
            }
        }
    }

    /// Sends the first of those that wait, from its beginning. Nothing is sent
    /// while no viewer is there, who gets it later.
    fn send(&self) {
        if let Some(blob) = self.waiting.front() {
            self.line.behind.send(blob.clone().cut().map(Item::Blob));
        }
    }
}
