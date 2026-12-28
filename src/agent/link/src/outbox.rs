// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What an agent has to say, kept until it has been sent.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard},
};

use tokio::sync::Notify;
use wire::{AgentMessage, agent_message::Body};

/// Messages kept while there is no connection. The oldest go first.
const LIMIT: usize = 1000;

/// What waits to be sent. In memory: messages worth surviving a restart will
/// be kept on disk behind the same three steps, [`push`](Self::push),
/// [`first`](Self::first) and [`sent`](Self::sent).
#[derive(Clone, Default)]
pub struct Outbox(Arc<Inner>);

#[derive(Default)]
struct Inner {
    queue: Mutex<Queue>,
    added: Notify,
}

#[derive(Default)]
struct Queue {
    messages: VecDeque<(u64, AgentMessage)>,
    serial: u64,
}

impl Outbox {
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.0.queue.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Adds a message. Facts replace ones not sent yet: only the latest count.
    pub fn push(&self, message: impl Into<AgentMessage>) {
        let message = message.into();
        let mut queue = self.queue();
        if matches!(message.body, Some(Body::Facts(_))) {
            queue
                .messages
                .retain(|(_, m)| !matches!(m.body, Some(Body::Facts(_))));
        }
        if queue.messages.len() >= LIMIT {
            queue.messages.pop_front();
        }
        queue.serial += 1;
        let serial = queue.serial;
        queue.messages.push_back((serial, message));
        drop(queue);
        self.0.added.notify_one();
    }

    /// The oldest message, once there is one. It stays until [`sent`](Self::sent).
    pub(crate) async fn first(&self) -> (u64, AgentMessage) {
        loop {
            if let Some(first) = self.queue().messages.front().cloned() {
                return first;
            }
            self.0.added.notified().await;
        }
    }

    pub(crate) fn sent(&self, serial: u64) {
        self.queue().messages.retain(|(s, _)| *s != serial);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(name: &str) -> wire::Facts {
        wire::Facts {
            host_name: name.into(),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn messages_wait_until_they_are_sent() {
        let outbox = Outbox::default();
        outbox.push(facts("a"));
        outbox.push(wire::UpdateProblem::default());
        outbox.push(facts("b"));

        let (serial, first) = outbox.first().await;
        assert!(matches!(first.body, Some(Body::UpdateProblem(_))));
        assert_eq!(outbox.first().await.0, serial);
        outbox.sent(serial);
        let (serial, second) = outbox.first().await;
        assert_eq!(second, facts("b").into());

        // Newer facts arrived while these were on their way.
        outbox.push(facts("c"));
        outbox.sent(serial);
        assert_eq!(outbox.first().await.1, facts("c").into());
    }

    #[tokio::test]
    async fn a_long_absence_does_not_fill_the_memory() {
        let outbox = Outbox::default();
        for _ in 0..LIMIT + 5 {
            outbox.push(wire::UpdateProblem::default());
        }
        assert_eq!(outbox.queue().messages.len(), LIMIT);
        assert_eq!(outbox.first().await.0, 6);
    }
}
