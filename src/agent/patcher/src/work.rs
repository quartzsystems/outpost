// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Downloading and installing, on a thread of its own: every update is asked
//! about right before it starts, and every install is on the disk by then.

use std::{
    collections::HashMap,
    io,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

use link::Queues;
use tokio::sync::mpsc::UnboundedSender;
use updates::{Failure, Outcome, Update, UpdateId, Watch};
use uuid::Uuid;
use wire::{Message as _, UpdateDetails, UpdateInstall, record::Body, update_install};

use crate::{
    now,
    plan::Applies,
    report,
    store::{Begun, Store},
};

/// What the work looks at before each update, for it may have changed.
#[derive(Default)]
pub struct Gate {
    pub policy: Mutex<Applies>,
    pub stop: AtomicBool,
}

impl Gate {
    pub fn policy(&self) -> MutexGuard<'_, Applies> {
        self.policy.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The installs under way, on the disk.
pub struct Journal {
    store: Store,
    begun: Mutex<Vec<Begun>>,
}

impl Journal {
    pub fn open(store: Store) -> Self {
        let begun = Mutex::new(store.begun());
        Self { store, begun }
    }

    fn all(&self) -> MutexGuard<'_, Vec<Begun>> {
        self.begun.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Those nobody heard the end of.
    pub fn open_ones(&self) -> Vec<Begun> {
        self.all().clone()
    }

    fn begin(&self, begun: Begun) -> io::Result<()> {
        let mut all = self.all();
        all.push(begun);
        self.store.note_begun(&all).inspect_err(|_| {
            all.pop();
        })
    }

    /// Tells the server how one ended, then forgets it. Interrupted in
    /// between it is told again, which the server knows by its id.
    pub fn over(&self, begun: &Begun, end: Result<bool, &Failure>, queues: &Queues) {
        let failure = end.err();
        queues.push(Body::UpdateInstall(UpdateInstall {
            id: begun.id.clone(),
            run_id: begun.run.clone(),
            details: UpdateDetails::decode(&*begun.details).ok(),
            started_at_ms: begun.at,
            finished_at_ms: link::clock_ms().max(begun.at),
            result: if failure.is_some() {
                update_install::Result::Failed
            } else {
                update_install::Result::Succeeded
            }
            .into(),
            error_code: failure.map_or(0, |f| f.code),
            error: failure.map(|f| f.text.clone()).unwrap_or_default(),
            restart_needed: end.is_ok_and(|restart| restart),
        }));
        self.forget(begun);
    }

    fn forget(&self, begun: &Begun) {
        let mut all = self.all();
        all.retain(|b| b.id != begun.id);
        if let Err(e) = self.store.note_begun(&all) {
            tracing::warn!(error = %e, "cannot note that an install ended");
        }
    }
}

/// Who wants updates installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Why {
    /// The policy, while the update's span is open.
    Schedule,
    /// A run: everything the policy would install.
    All(String),
    /// A run: just these, whatever the policy says of them.
    These(String),
}

impl Why {
    fn run(&self) -> &str {
        match self {
            Self::Schedule => "",
            Self::All(run) | Self::These(run) => run,
        }
    }

    fn allows(&self, policy: &Applies, update: &Update) -> bool {
        match self {
            Self::Schedule => policy
                .schedule(update)
                .is_some_and(|s| now().open(s).is_some()),
            Self::All(_) => policy.deploys(update),
            Self::These(_) => true,
        }
    }
}

/// What the work tells of each update.
#[derive(Debug)]
pub enum Step {
    Begun(UpdateId),
    Over(UpdateId, Result<Outcome, Failure>),
}

pub struct Installing {
    pub gate: Arc<Gate>,
    pub journal: Arc<Journal>,
    pub queues: Queues,
    pub steps: UnboundedSender<Step>,
    pub updates: HashMap<UpdateId, Update>,
    pub why: Why,
    /// The one that is being installed.
    pub current: Option<Begun>,
}

impl Watch for Installing {
    fn may_start(&mut self, id: &UpdateId) -> bool {
        let Some(update) = self.updates.get(id) else {
            return false;
        };
        if self.gate.stop.load(Ordering::Relaxed) || !self.why.allows(&self.gate.policy(), update) {
            return false;
        }
        let begun = Begun {
            id: Uuid::now_v7().to_string(),
            run: self.why.run().to_owned(),
            details: report::details(update).encode_to_vec(),
            at: link::clock_ms(),
        };
        if let Err(e) = self.journal.begin(begun.clone()) {
            // It might be installed twice, or without anybody hearing of it.
            tracing::error!(update = update.title, error = %e, "cannot note an install; not started");
            return false;
        }
        tracing::info!(update = update.title, "installing an update");
        self.current = Some(begun);
        let _ = self.steps.send(Step::Begun(id.clone()));
        true
    }

    fn finished(&mut self, id: &UpdateId, result: Result<Outcome, Failure>) {
        if let Some(begun) = self.current.take() {
            match &result {
                Ok(Outcome::Done { restart_needed }) => {
                    self.journal.over(&begun, Ok(*restart_needed), &self.queues);
                }
                // Nothing was installed, so there is nothing to tell.
                Ok(Outcome::NotNeeded) => self.journal.forget(&begun),
                Err(failure) => {
                    tracing::warn!(update = %id, error = %failure, "an update failed");
                    self.journal.over(&begun, Err(failure), &self.queues);
                }
            }
        }
        let _ = self.steps.send(Step::Over(id.clone(), result));
    }
}

pub struct Fetching {
    pub gate: Arc<Gate>,
    pub steps: UnboundedSender<Step>,
    pub updates: HashMap<UpdateId, Update>,
}

impl Watch for Fetching {
    fn may_start(&mut self, id: &UpdateId) -> bool {
        let policy = self.gate.policy();
        let may = !self.gate.stop.load(Ordering::Relaxed)
            && self
                .updates
                .get(id)
                .is_some_and(|u| policy.schedule(u).is_some())
            && policy
                .automation()
                .is_some_and(|s| now().open(&s.download).is_some());
        if may {
            let _ = self.steps.send(Step::Begun(id.clone()));
        }
        may
    }

    fn finished(&mut self, id: &UpdateId, result: Result<Outcome, Failure>) {
        if let Err(e) = &result {
            tracing::warn!(update = %id, error = %e, "cannot download an update");
        }
        let _ = self.steps.send(Step::Over(id.clone(), result));
    }
}
