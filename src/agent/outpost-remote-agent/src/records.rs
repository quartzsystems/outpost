// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What the server is told for a session's record, also if the connection is
//! lost meanwhile.

use std::{
    collections::VecDeque,
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant},
};

use tokio::sync::Notify;
use wire::{SILENCE_LIMIT, remote::Happened};

/// What was sent longer ago than this has arrived: the connection would have
/// been given up else.
const ARRIVED_AFTER: Duration = Duration::from_secs(2 * SILENCE_LIMIT.as_secs());

#[derive(Default)]
pub struct Records {
    all: Mutex<All>,
    woken: Notify,
}

#[derive(Default)]
struct All {
    new: VecDeque<Happened>,
    /// The server knows files and transfers by their numbers, and may be told
    /// of them twice.
    sent: VecDeque<(Instant, Happened)>,
}

impl Records {
    fn all(&self) -> MutexGuard<'_, All> {
        self.all.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn add(&self, happened: Happened) {
        self.all().new.push_back(happened);
        self.woken.notify_one();
    }

    /// There is another connection: what was sent of late may not have
    /// arrived.
    pub fn again(&self) {
        let mut all = self.all();
        let all = &mut *all;
        for (at, happened) in all.sent.drain(..).rev() {
            if at.elapsed() < ARRIVED_AFTER {
                all.new.push_front(happened);
            }
        }
    }

    /// The next one to send. Nothing is lost if this is dropped.
    pub async fn next(&self) -> Happened {
        loop {
            {
                let mut all = self.all();
                while all
                    .sent
                    .pop_front_if(|(at, _)| at.elapsed() > ARRIVED_AFTER)
                    .is_some()
                {}
                if let Some(next) = all.new.pop_front() {
                    if next.file.is_some() || next.transfer.is_some() {
                        all.sent.push_back((Instant::now(), next.clone()));
                    }
                    return next;
                }
            }
            self.woken.notified().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use wire::remote::{FileMoved, What};

    use super::*;

    #[tokio::test]
    async fn files_are_told_of_again_on_another_connection_and_switches_are_not() {
        let records = Records::default();
        let file = |index| Happened {
            what: What::File.into(),
            file: Some(FileMoved {
                index,
                ..FileMoved::default()
            }),
            ..Happened::default()
        };
        let switch = Happened {
            what: What::BlockInput.into(),
            on: Some(true),
            ..Happened::default()
        };
        records.add(file(0));
        records.add(switch.clone());
        records.add(file(1));
        records.add(file(2));
        let first = [records.next().await, records.next().await];
        assert_eq!(first, [file(0), switch]);
        assert_eq!(records.next().await, file(1));
        records.again();
        for index in 0..3 {
            assert_eq!(records.next().await, file(index));
        }
    }
}
