// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The virtual machines on this device, for the server.

use std::time::Duration;

use link::Outbox;
use tokio::{sync::mpsc, task::spawn_blocking};
use wire::{Guest, GuestsPart, MAX_PART_BYTES, Message};

/// Half of the minute within which a change is to be known.
pub const LOOK_EVERY: Duration = Duration::from_secs(30);

/// What a look found, and who looked.
pub type Found = (guests::Guests, Result<Option<Vec<Guest>>, String>);

#[derive(Default)]
pub struct Guests {
    /// `None` while it looks.
    looker: Option<guests::Guests>,
    looked: bool,
    /// The next look is to be a whole one.
    whole: bool,
    last: Option<Vec<GuestsPart>>,
    connected: bool,
    problem: String,
}

impl Guests {
    /// Looks beside everything else, for it may take a while. One look at a
    /// time.
    pub fn look(&mut self, whole: bool, to: &mpsc::Sender<Found>) {
        self.whole |= whole;
        let looker = if self.looked {
            self.looker.take()
        } else {
            Some(guests::Guests::default())
        };
        let Some(mut looker) = looker else { return };
        self.looked = true;
        let (whole, to) = (std::mem::take(&mut self.whole), to.clone());
        spawn_blocking(move || {
            let found = looker.look(whole);
            // Nobody listens any more when the agent ends.
            let _ = to.blocking_send((looker, found));
        });
    }

    pub fn found(&mut self, (looker, found): Found, outbox: &Outbox) {
        self.looker = Some(looker);
        match found {
            Ok(None) => self.problem.clear(),
            Ok(Some(list)) => {
                self.problem.clear();
                self.last = Some(parts(list));
                self.send(outbox);
            }
            Err(e) => {
                // Not twice a minute.
                if e != self.problem {
                    tracing::warn!(error = e, "cannot list the virtual machines");
                    self.problem = e;
                }
            }
        }
    }

    /// The server may have missed the last list, or be another one.
    pub fn connected(&mut self, outbox: &Outbox) {
        self.connected = true;
        self.send(outbox);
    }

    pub fn disconnected(&mut self) {
        self.connected = false;
    }

    fn send(&self, outbox: &Outbox) {
        if self.connected {
            for part in self.last.iter().flatten() {
                outbox.push(part.clone());
            }
        }
    }
}

fn parts(list: Vec<Guest>) -> Vec<GuestsPart> {
    let mut parts = vec![GuestsPart::default()];
    let mut bytes = 0;
    for guest in list {
        // Its tag and length, too.
        let more = guest.encoded_len() + 6;
        if bytes + more > MAX_PART_BYTES - 16 && bytes > 0 {
            parts.push(GuestsPart {
                index: u32::try_from(parts.len()).unwrap_or(u32::MAX),
                ..GuestsPart::default()
            });
            bytes = 0;
        }
        bytes += more;
        if let Some(part) = parts.last_mut() {
            part.guests.push(guest);
        }
    }
    if let Some(part) = parts.last_mut() {
        part.last = true;
    }
    parts
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn list(n: usize) -> Vec<Guest> {
        (0..n)
            .map(|i| Guest {
                id: i.to_string(),
                name: "x".repeat(100),
                ..Guest::default()
            })
            .collect()
    }

    #[test]
    fn a_list_is_sent_in_small_parts() {
        for n in [0, 1, 1000] {
            let parts = parts(list(n));
            assert_eq!(parts.len() > 1, n == 1000);
            for (i, part) in parts.iter().enumerate() {
                assert_eq!(part.index as usize, i);
                assert_eq!(part.last, i + 1 == parts.len());
                assert!(part.encoded_len() <= MAX_PART_BYTES);
            }
            let all: Vec<_> = parts.into_iter().flat_map(|p| p.guests).collect();
            assert_eq!(all, list(n));
        }
    }

    #[tokio::test]
    async fn the_last_list_is_sent_on_every_connection() {
        let outbox = Outbox::default();
        let mut guests = Guests::default();
        let (to, mut found) = mpsc::channel(1);
        guests.look(false, &to);
        // The one that looks is away.
        guests.look(true, &to);
        assert!(guests.whole);
        let (looker, _) = found.recv().await.unwrap();
        guests.found((looker, Ok(Some(list(2)))), &outbox);
        assert!(outbox.is_empty());
        guests.connected(&outbox);
        assert_eq!(outbox.len(), 1);
        guests.look(false, &to);
        assert!(!guests.whole);
        let (looker, _) = found.recv().await.unwrap();
        guests.found((looker, Ok(None)), &outbox);
        assert_eq!(outbox.len(), 1);
        guests.disconnected();
        guests.connected(&outbox);
        assert_eq!(outbox.len(), 2);
    }
}
