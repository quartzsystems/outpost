// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A session's files on the device: read and written by the service, with its
//! rights and whether anybody is signed in or not. One thread deals with what
//! the viewer says about them, in order; the disk may take its time.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering, mpsc},
    thread::{self, JoinHandle},
};

use files::{Order, Told, Transfers, notes};
use session::{
    bulk::{Item, Receipt},
    line::Line,
};
use wire::remote::{
    DeviceMessage, FileMoved, FileOutcome, Happened, ListFolder, StartTransfer, StopTransfer,
    TransferMoved, What, file_outcome::Outcome, viewer_message::Body,
};

use crate::{orders::Seen, records::Records, session::Say, stage::Stage};

/// Where it is noted what a transfer may leave behind, in the agent's state.
pub fn notes_in(state: &Path) -> PathBuf {
    state.join("transfers")
}

enum Do {
    Heard(Body, Receipt),
    /// A transfer has something to say itself.
    Told(u64, Told),
    End,
}

/// Ends all transfers when it is dropped, and removes what is there in part,
/// unless the device restarts and goes on with them.
pub struct Files {
    say: mpsc::Sender<Do>,
    thread: Option<JoinHandle<()>>,
}

impl Files {
    pub fn new(
        line: Arc<Line<Say>>,
        records: Arc<Records>,
        stage: Arc<dyn Stage>,
        seen: Seen,
        notes: PathBuf,
        session: String,
    ) -> Self {
        let (say, told) = mpsc::channel();
        let again = say.clone();
        let thread = thread::spawn(move || {
            let tell = Arc::new(move |id, told| {
                let _ = again.send(Do::Told(id, told));
            });
            Worker {
                transfers: Transfers::new(line.behind.clone(), notes, session, tell),
                line,
                records,
                stage,
                seen,
                about: BTreeMap::new(),
            }
            .run(&told);
        });
        Self {
            say,
            thread: Some(thread),
        }
    }

    /// Something about files, and what it counts for.
    pub fn heard(&self, body: Body, receipt: Receipt) {
        let _ = self.say.send(Do::Heard(body, receipt));
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        let _ = self.say.send(Do::End);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// What the record says of a transfer at its end.
struct AboutIt {
    to_device: bool,
    folder: String,
}

struct Worker {
    transfers: Transfers,
    line: Arc<Line<Say>>,
    records: Arc<Records>,
    stage: Arc<dyn Stage>,
    seen: Seen,
    about: BTreeMap<u64, AboutIt>,
}

impl Worker {
    fn run(mut self, told: &mpsc::Receiver<Do>) {
        while let Ok(next) = told.recv() {
            match next {
                Do::Heard(body, receipt) => self.heard(body, receipt),
                Do::Told(id, told) => self.told(id, told),
                Do::End => {
                    if self.seen.is_restarting() {
                        self.transfers.leave();
                    }
                    return;
                }
            }
        }
    }

    fn say(&self, message: impl Into<DeviceMessage>) {
        self.line.say(Say::Now(message.into()));
    }

    fn heard(&mut self, body: Body, receipt: Receipt) {
        match body {
            Body::ListFolder(asked) => self.list(asked),
            Body::StartTransfer(start) => {
                let id = start.transfer;
                if let Err(trouble) = self.start(start) {
                    self.over(id, Some(&trouble), &trouble);
                }
            }
            Body::FileBegin(b) => self.transfers.item(b.transfer, Item::Begin(b), receipt),
            Body::FilePiece(p) => self.transfers.item(p.transfer, Item::Piece(p), receipt),
            Body::FileEnd(e) => self.transfers.item(e.transfer, Item::End(e), receipt),
            Body::AllSent(a) => self.transfers.item(a.transfer, Item::AllSent(a), receipt),
            Body::Decide(d) => {
                let order = Order::Decide(d.index, d.existing(), d.all);
                self.transfers.tell(d.transfer, order);
            }
            Body::FileOutcome(outcome) => {
                if self.transfers.outcome(&outcome) {
                    self.record(false, &outcome);
                }
            }
            Body::StopTransfer(stop) => {
                let ended = match stop.trouble.as_str() {
                    _ if stop.done => "done",
                    "" => "cancelled",
                    trouble => trouble,
                };
                self.over(stop.transfer, None, ended);
            }
            _ => {}
        }
    }

    /// Whoever looks at a slow drive holds nobody up.
    fn list(&self, asked: ListFolder) {
        let (stage, line) = (self.stage.clone(), self.line.clone());
        thread::spawn(move || {
            let start = if asked.start {
                stage.start_folder()
            } else {
                None
            };
            let drives = if asked.start || asked.path.is_empty() {
                stage.drives()
            } else {
                Vec::new()
            };
            let folders = files::list(&asked, start.as_deref(), &drives);
            line.behind.send(folders.into_iter().map(Item::Folder));
        });
    }

    fn start(&mut self, start: StartTransfer) -> Result<(), String> {
        let id = start.transfer;
        let new = self.transfers.progress(id).is_none();
        if start.to_device {
            if new {
                let from = start.again.then_some(start.unknown_from);
                self.transfers.take(id, start.folder.clone().into(), from)?;
            }
            if start.again {
                self.transfers.tell(id, Order::Again);
            }
        } else {
            let sources: Vec<PathBuf> = start.sources.iter().map(Into::into).collect();
            if new {
                self.transfers.give_later(id, sources)?;
            }
            self.transfers.give(id, start.go_on_from);
        }
        self.about.entry(id).or_insert_with(|| {
            let first = start.sources.first().map(Path::new);
            let folder = first.and_then(Path::parent).map(files::shown);
            AboutIt {
                to_device: start.to_device,
                folder: folder.unwrap_or(start.folder),
            }
        });
        Ok(())
    }

    fn told(&mut self, id: u64, told: Told) {
        match told {
            Told::Outcome(outcome) => {
                self.record(true, &outcome);
                self.say(outcome);
            }
            Told::OutcomeAgain(outcome) => self.say(outcome),
            Told::GoOnFrom(from) => self.say(from),
            Told::Exists(exists) => self.say(exists),
            Told::Ended(None) => self.over(id, Some(""), "done"),
            Told::Ended(Some(why)) => self.over(id, Some(&why), &why),
        }
    }

    /// A file has arrived, on this side or the other.
    fn record(&self, to_device: bool, outcome: &FileOutcome) {
        if outcome.outcome() != Outcome::Stored || outcome.folder {
            return;
        }
        let path = if to_device {
            &outcome.path
        } else {
            &outcome.source
        };
        self.records.add(Happened {
            what: What::File.into(),
            file: Some(FileMoved {
                to_device,
                path: path.clone(),
                size: outcome.size,
                sha256: outcome.sha256.clone(),
                transfer: outcome.transfer,
                index: outcome.index,
            }),
            ..Happened::default()
        });
    }

    /// Ends a transfer, and tells the viewer with this trouble unless it was
    /// the viewer who said so.
    fn over(&mut self, id: u64, tell: Option<&str>, ended: &str) {
        let progress = self.transfers.progress(id);
        self.transfers.stop(id);
        if let Some(trouble) = tell {
            self.say(StopTransfer {
                transfer: id,
                trouble: trouble.to_owned(),
                done: trouble.is_empty(),
            });
        }
        let (Some(progress), Some(about)) = (progress, self.about.remove(&id)) else {
            return;
        };
        let count = |n: &std::sync::atomic::AtomicU64| n.load(Ordering::Relaxed);
        self.records.add(Happened {
            what: What::Transfer.into(),
            transfer: Some(TransferMoved {
                to_device: about.to_device,
                folder: about.folder,
                files: count(&progress.files) - count(&progress.failed) - count(&progress.skipped),
                bytes: count(&progress.bytes),
                failed: count(&progress.failed),
                ended: ended.to_owned(),
                transfer: id,
            }),
            ..Happened::default()
        });
    }
}

/// Removes what transfers of an earlier process left behind, but for those of
/// the session `except`.
pub fn sweep(state: &Path, except: Option<&str>) {
    notes::sweep(&notes_in(state), except);
}
