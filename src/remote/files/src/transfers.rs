// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! All transfers of a session on one of its sides.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
};

use session::bulk::{Behind, Item, Receipt};
use wire::remote::{FileOutcome, GoOnFrom};

use crate::{Give, Giver, Order, Progress, Take, Taker, Told};

/// At the same time. Each has threads of its own.
const MOST: usize = 64;

/// Is told what a transfer has to say, by its number.
pub type Tells = Arc<dyn Fn(u64, Told) + Send + Sync>;

pub struct Transfers {
    behind: Arc<Behind>,
    notes: PathBuf,
    session: String,
    tell: Tells,
    all: Mutex<BTreeMap<u64, One>>,
}

struct One {
    half: Half,
    progress: Arc<Progress>,
    known: Known,
}

enum Half {
    Takes(Taker),
    /// `None` while the other side is gone.
    Gives(Vec<PathBuf>, Option<Giver>),
}

/// The files whose outcome was heard.
#[derive(Default)]
struct Known {
    /// All before this one, and these.
    before: u64,
    others: BTreeSet<u64>,
}

impl Known {
    /// Whether that is something new.
    fn add(&mut self, index: u64) -> bool {
        if index < self.before || !self.others.insert(index) {
            return false;
        }
        while self.others.remove(&self.before) {
            self.before += 1;
        }
        true
    }
}

impl Transfers {
    /// `notes` is where it is written down what may be left behind, of this
    /// session.
    pub fn new(behind: Arc<Behind>, notes: PathBuf, session: String, tell: Tells) -> Self {
        Self {
            behind,
            notes,
            session,
            tell,
            all: Mutex::default(),
        }
    }

    fn all(&self) -> MutexGuard<'_, BTreeMap<u64, One>> {
        self.all.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn tells(&self, id: u64) -> crate::Tell {
        let tell = self.tell.clone();
        Arc::new(move |told| tell(id, told))
    }

    fn has_room(&self) -> Result<(), String> {
        if self.all().len() < MOST {
            Ok(())
        } else {
            Err("there are too many at the same time".into())
        }
    }

    /// Writes what comes into this folder. `again_from`: another process began
    /// it; see [`Take::again_from`].
    pub fn take(&self, id: u64, folder: PathBuf, again_from: Option<u64>) -> Result<(), String> {
        self.has_room()?;
        let progress = Arc::new(Progress::default());
        let take = Take {
            transfer: id,
            folder,
            notes: self.notes.clone(),
            session: self.session.clone(),
            again_from,
            progress: progress.clone(),
        };
        let taker = Taker::start(take, self.tells(id))?;
        let one = One {
            half: Half::Takes(taker),
            progress,
            known: Known::default(),
        };
        self.all().insert(id, one);
        Ok(())
    }

    /// Notes a transfer that sends these, which [`give`](Self::give) begins.
    pub fn give_later(&self, id: u64, sources: Vec<PathBuf>) -> Result<(), String> {
        self.has_room()?;
        let one = One {
            half: Half::Gives(sources, None),
            progress: Arc::default(),
            known: Known::default(),
        };
        self.all().insert(id, one);
        Ok(())
    }

    /// Sends, from the beginning or from where the other side says.
    pub fn give(&self, id: u64, from: Option<GoOnFrom>) {
        let tell = self.tells(id);
        let mut all = self.all();
        let Some(one) = all.get_mut(&id) else { return };
        let Half::Gives(sources, giver) = &mut one.half else {
            return;
        };
        // The one before is gone before this one says that it is there.
        *giver = None;
        let give = Give {
            transfer: id,
            sources: sources.clone(),
            from,
            progress: one.progress.clone(),
        };
        *giver = Some(Giver::start(give, self.behind.clone(), tell));
    }

    /// Something has come for one that takes.
    pub fn item(&self, id: u64, item: Item, receipt: Receipt) {
        self.tell(id, Order::Item(item, receipt));
    }

    /// Whether there is one that takes.
    pub fn tell(&self, id: u64, order: Order) -> bool {
        let all = self.all();
        match all.get(&id).map(|one| &one.half) {
            Some(Half::Takes(taker)) => {
                taker.tell(order);
                true
            }
            _ => false,
        }
    }

    /// The other side has said what became of a file; whether that is news.
    pub fn outcome(&self, outcome: &FileOutcome) -> bool {
        let mut all = self.all();
        let Some(one) = all.get_mut(&outcome.transfer) else {
            return false;
        };
        let Half::Gives(_, giver) = &one.half else {
            return false;
        };
        if let Some(giver) = giver {
            giver.outcome(outcome.index);
        }
        let new = one.known.add(outcome.index);
        if new {
            one.progress.count(outcome);
        }
        new
    }

    /// The first file whose outcome was not heard.
    pub fn unknown_from(&self, id: u64) -> u64 {
        self.all().get(&id).map_or(0, |one| one.known.before)
    }

    pub fn progress(&self, id: u64) -> Option<Arc<Progress>> {
        self.all().get(&id).map(|one| one.progress.clone())
    }

    /// Ends one, and removes what is there of it in part before it returns.
    /// `false` if there is none.
    pub fn stop(&self, id: u64) -> bool {
        // Whoever ends it has to say something, for which this is not held.
        let one = self.all().remove(&id);
        one.is_some()
    }

    /// Ends all of them, but leaves what is there in part for another process.
    pub fn leave(&self) {
        let all = std::mem::take(&mut *self.all());
        for one in all.values() {
            if let Half::Takes(taker) = &one.half {
                taker.tell(Order::Leave);
            }
        }
    }
}
