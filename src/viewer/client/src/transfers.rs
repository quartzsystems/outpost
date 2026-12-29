// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A session's files on the viewer's side, which begins every transfer, and
//! begins it again when the connection was lost.

use std::{
    collections::{BTreeMap, hash_map::RandomState},
    hash::{BuildHasher, Hasher},
    path::PathBuf,
    sync::{Arc, mpsc},
    thread::{self, JoinHandle},
};

use files::{Order, Progress, Told, Transfers};
use session::{
    bulk::{Item, Receipt},
    line::Line,
};
use tokio::sync::mpsc::UnboundedSender;
use wire::remote::{
    Existing, FileOutcome, GoOnFrom, StartTransfer, StopTransfer, ViewerMessage,
    device_message::Body, file_outcome::Outcome,
};

use crate::connection::{Event, Say};

/// What is wanted with files.
#[derive(Debug, Clone)]
pub enum Files {
    /// Files and folders here, into a folder on the device.
    Send(Vec<PathBuf>, String),
    /// Files and folders on the device, into a folder here.
    Receive(Vec<String>, PathBuf),
    Cancel(u64),
    /// What to do with a file that is there already: of this transfer, the one
    /// with this number, or all.
    Decide {
        transfer: u64,
        index: u64,
        existing: Existing,
        all: bool,
    },
}

/// A transfer, whenever something about it is new.
#[derive(Debug, Clone)]
pub struct Transfer {
    pub id: u64,
    pub to_device: bool,
    /// What people call it, and where it goes.
    pub name: String,
    pub folder: String,
    pub progress: Arc<Progress>,
    pub state: Going,
    /// Where the first of it is, once that is there.
    pub place: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Going {
    On,
    Done,
    Cancelled,
    /// For people.
    Failed(String),
}

pub(crate) enum Do {
    Want(Files),
    Heard(Body, Receipt),
    Told(u64, Told),
    /// The two sides are joined, perhaps again.
    Joined,
    End,
}

pub(crate) type Tell = UnboundedSender<Event>;

/// Ends all transfers when it is dropped, and removes what is there in part.
pub(crate) struct Worker {
    say: mpsc::Sender<Do>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    pub fn new(line: Arc<Line<Say>>, notes: PathBuf, tell: Tell) -> Self {
        let (say, told) = mpsc::channel();
        let again = say.clone();
        let thread = thread::spawn(move || {
            let heard = Arc::new(move |id, told| {
                let _ = again.send(Do::Told(id, told));
            });
            let session = "viewer".to_owned();
            Work {
                transfers: Transfers::new(line.behind.clone(), notes, session, heard),
                line,
                tell,
                all: BTreeMap::new(),
                done: Vec::new(),
            }
            .run(&told);
        });
        Self {
            say,
            thread: Some(thread),
        }
    }

    pub fn tell(&self, what: Do) {
        let _ = self.say.send(what);
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.say.send(Do::End);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Work {
    transfers: Transfers,
    line: Arc<Line<Say>>,
    tell: Tell,
    /// Those that go on, with what the device is asked for.
    all: BTreeMap<u64, (Transfer, Vec<String>)>,
    /// Those that were taken to their end, in case the device has not heard.
    done: Vec<u64>,
}

/// One that no other has.
fn number() -> u64 {
    // Keyed by the system's own random numbers.
    RandomState::new().build_hasher().finish()
}

/// What a transfer of these is called.
fn called<'a>(mut paths: impl ExactSizeIterator<Item = &'a str>) -> String {
    let count = paths.len();
    let last = |p: &str| {
        let name = p.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next();
        name.unwrap_or(p).to_owned()
    };
    match (count, paths.next()) {
        (1, Some(one)) => last(one),
        (2.., Some(first)) => format!("{} and {} more", last(first), count - 1),
        _ => String::new(),
    }
}

impl Work {
    fn run(mut self, told: &mpsc::Receiver<Do>) {
        while let Ok(next) = told.recv() {
            match next {
                Do::Want(files) => self.want(files),
                Do::Heard(body, receipt) => self.heard(body, receipt),
                Do::Told(id, told) => self.told(id, told),
                Do::Joined => self.joined(),
                Do::End => return,
            }
        }
    }

    fn event(&self, event: Event) {
        let _ = self.tell.send(event);
    }

    fn say(&self, message: impl Into<ViewerMessage>) {
        self.line.say(Say::Now(message.into()));
    }

    fn want(&mut self, files: Files) {
        let id = number();
        match files {
            Files::Send(sources, folder) => {
                let names: Vec<_> = sources.iter().map(|s| files::shown(s)).collect();
                let name = called(names.iter().map(String::as_str));
                let done = self.transfers.give_later(id, sources);
                self.begin(id, true, name, folder, Vec::new(), done);
            }
            Files::Receive(sources, folder) => {
                let name = called(sources.iter().map(String::as_str));
                let done = self.transfers.take(id, folder.clone(), None);
                self.begin(id, false, name, files::shown(&folder), sources, done);
            }
            Files::Cancel(id) => {
                self.stop(id, "");
                self.over(id, Going::Cancelled);
            }
            Files::Decide {
                transfer,
                index,
                existing,
                all,
            } => {
                let here = Order::Decide(index, existing, all);
                if !self.transfers.tell(transfer, here) {
                    self.say(wire::remote::Decide {
                        transfer,
                        index,
                        existing: existing.into(),
                        all,
                    });
                }
            }
        }
    }

    fn begin(
        &mut self,
        id: u64,
        to_device: bool,
        name: String,
        folder: String,
        sources: Vec<String>,
        done: Result<(), String>,
    ) {
        let transfer = Transfer {
            id,
            to_device,
            name,
            folder,
            progress: self.transfers.progress(id).unwrap_or_default(),
            state: Going::On,
            place: None,
        };
        self.all.insert(id, (transfer.clone(), sources));
        self.event(Event::Transfer(transfer));
        match done {
            Ok(()) => {
                self.start(id, false, None);
                self.transfers.give(id, None);
            }
            Err(why) => self.over(id, Going::Failed(why)),
        }
    }

    /// Asks the device for its half.
    fn start(&self, id: u64, again: bool, go_on_from: Option<GoOnFrom>) {
        let Some((transfer, sources)) = self.all.get(&id) else {
            return;
        };
        let folder = if transfer.to_device {
            transfer.folder.clone()
        } else {
            String::new()
        };
        self.say(StartTransfer {
            transfer: id,
            to_device: transfer.to_device,
            folder,
            sources: sources.clone(),
            again,
            unknown_from: self.transfers.unknown_from(id),
            go_on_from,
        });
    }

    fn stop(&self, id: u64, trouble: &str) {
        self.say(StopTransfer {
            transfer: id,
            trouble: trouble.to_owned(),
            done: false,
        });
    }

    fn is_done(&self, id: u64) {
        self.say(StopTransfer {
            transfer: id,
            done: true,
            ..StopTransfer::default()
        });
    }

    fn joined(&self) {
        for id in &self.done {
            self.is_done(*id);
        }
        for (id, (transfer, _)) in &self.all {
            if transfer.to_device {
                // It answers from where to go on.
                self.start(*id, true, None);
            } else {
                self.transfers.tell(*id, Order::Again);
            }
        }
    }

    fn heard(&mut self, body: Body, receipt: Receipt) {
        match body {
            Body::FileBegin(b) => self.transfers.item(b.transfer, Item::Begin(b), receipt),
            Body::FilePiece(p) => self.transfers.item(p.transfer, Item::Piece(p), receipt),
            Body::FileEnd(e) => self.transfers.item(e.transfer, Item::End(e), receipt),
            Body::AllSent(a) => self.transfers.item(a.transfer, Item::AllSent(a), receipt),
            Body::FileOutcome(outcome) => {
                if self.transfers.outcome(&outcome) {
                    self.outcome(&outcome);
                }
            }
            Body::GoOnFrom(from) => self.transfers.give(from.transfer, Some(from)),
            Body::FileExists(exists) => self.event(Event::Exists(exists)),
            Body::StopTransfer(stop) => {
                let state = if stop.done {
                    Going::Done
                } else {
                    Going::Failed(stop.trouble)
                };
                self.over(stop.transfer, state);
            }
            _ => {}
        }
    }

    fn told(&mut self, id: u64, told: Told) {
        match told {
            Told::Outcome(outcome) => {
                self.outcome(&outcome);
                self.say(outcome);
            }
            Told::OutcomeAgain(outcome) => self.say(outcome),
            Told::GoOnFrom(from) => self.start(id, true, Some(from)),
            Told::Exists(exists) => self.event(Event::Exists(exists)),
            Told::Ended(None) => {
                self.is_done(id);
                self.done.push(id);
                self.over(id, Going::Done);
            }
            Told::Ended(Some(why)) => {
                self.stop(id, &why);
                self.over(id, Going::Failed(why));
            }
        }
    }

    /// What became of a file, on whichever side.
    fn outcome(&mut self, outcome: &FileOutcome) {
        let Some((transfer, _)) = self.all.get_mut(&outcome.transfer) else {
            return;
        };
        match outcome.outcome() {
            Outcome::Stored if transfer.place.is_none() => {
                transfer.place = Some(outcome.path.clone());
                let transfer = transfer.clone();
                self.event(Event::Transfer(transfer));
            }
            Outcome::Failed => self.event(Event::FileFailed(outcome.clone())),
            _ => {}
        }
    }

    fn over(&mut self, id: u64, state: Going) {
        self.transfers.stop(id);
        if let Some((mut transfer, _)) = self.all.remove(&id) {
            transfer.state = state;
            self.event(Event::Transfer(transfer));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_transfer_is_called_by_what_it_carries() {
        let name = |paths: &[&str]| called(paths.iter().copied());
        assert_eq!(name(&[r"C:\a\b.txt"]), "b.txt");
        assert_eq!(name(&["/home/a/"]), "a");
        assert_eq!(name(&[r"C:\"]), "C:");
        assert_eq!(name(&["a/b", "a/c", "a/d"]), "b and 2 more");
    }
}
