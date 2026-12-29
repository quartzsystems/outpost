// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What a side has to say through its connection, which comes and goes while
//! the session stays.

use std::{
    future::poll_fn,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    task::{Poll, Waker},
};

use wire::remote::BulkSeen;

use crate::{
    bulk::{Behind, Item, Taken},
    timing::now_us,
};

type Say<M> = Box<dyn Fn(M) + Send>;

pub struct Line<M> {
    /// To the connection there is now.
    say: Mutex<Option<Say<M>>>,
    pub behind: Arc<Behind>,
    pub taken: Arc<Taken>,
    /// There may be something in the one or the other.
    behind_waits: Arc<Waits>,
    taken_waits: Arc<Waits>,
}

/// Whoever waits for something to happen: one at a time.
#[derive(Default)]
struct Waits(Mutex<Option<Waker>>);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Waits {
    fn wake(&self) {
        let waits = lock(&self.0).take();
        if let Some(waker) = waits {
            waker.wake();
        }
    }

    /// Until there is something, which is looked for whenever this is woken.
    /// Nothing is lost if this is dropped.
    async fn until<T>(&self, look: impl Fn() -> Option<T>) -> T {
        poll_fn(|context| {
            // First, so that nothing that happens meanwhile is missed.
            *lock(&self.0) = Some(context.waker().clone());
            look().map_or(Poll::Pending, Poll::Ready)
        })
        .await
    }
}

impl<M> Default for Line<M> {
    fn default() -> Self {
        let (behind_waits, taken_waits) = (Arc::new(Waits::default()), Arc::new(Waits::default()));
        let wake = |waits: &Arc<Waits>| {
            let waits = waits.clone();
            move || waits.wake()
        };
        Self {
            say: Mutex::new(None),
            behind: Arc::new(Behind::new(wake(&behind_waits))),
            taken: Arc::new(Taken::new(wake(&taken_waits))),
            behind_waits,
            taken_waits,
        }
    }
}

impl<M> Line<M> {
    /// There is a new connection, which sends what `say` is given. It hears
    /// nothing of what was said to the one before.
    pub fn begin(&self, say: impl Fn(M) + Send + 'static) {
        *lock(&self.say) = Some(Box::new(say));
    }

    /// At once, if there is a connection.
    pub fn say(&self, message: M) {
        if let Some(say) = &*lock(&self.say) {
            say(message);
        }
    }

    /// The two sides are joined anew.
    pub fn joined(&self) {
        self.taken.joined();
        self.behind.joined();
    }

    /// What is next behind the pictures. Nothing is lost if this is dropped.
    pub async fn next_item(&self) -> Item {
        self.behind_waits.until(|| self.behind.next(now_us())).await
    }

    /// How much has come, once that is something new.
    pub async fn next_seen(&self) -> BulkSeen {
        self.taken_waits.until(|| self.taken.news()).await
    }
}
