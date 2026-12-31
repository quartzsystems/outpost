// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The messages agents and the server exchange (`proto/agent.proto`), those of
//! remote desktop sessions ([`remote`]), and the numbers both sides must agree
//! on.

use std::time::Duration;

pub use prost::Message;

// An inventory is larger than the other messages, but few are alive at once.
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::large_enum_variant)]
mod generated {
    // As the packages are, so that one finds the other's messages.
    pub mod agent {
        pub mod v1 {
            include!(concat!(env!("OUT_DIR"), "/outpost.agent.v1.rs"));
        }
    }
    pub mod remote {
        pub mod v1 {
            include!(concat!(env!("OUT_DIR"), "/outpost.remote.v1.rs"));
        }
    }
}

pub use generated::agent::v1::*;

pub mod pipe;
pub mod remote;

/// Either side sends a heartbeat after saying nothing else for this long.
pub const HEARTBEAT_EVERY: Duration = Duration::from_secs(10);

/// A connection not heard from for this long is dead. Two heartbeats may be
/// late, and a device still shows as offline within 30 seconds.
pub const SILENCE_LIMIT: Duration = Duration::from_secs(25);

/// How long either side waits for the other's next step of the handshake.
pub const HANDSHAKE_LIMIT: Duration = Duration::from_secs(15);

/// The largest message either side accepts.
pub const MAX_MESSAGE_BYTES: usize = 64 * 1024;

/// How often an agent measures.
pub const SAMPLE_EVERY: Duration = Duration::from_secs(5);

/// How many bytes of records or inventory go into one message at most, well
/// within [`MAX_MESSAGE_BYTES`].
pub const MAX_PART_BYTES: usize = 32 * 1024;

/// What is stored of a run's output: this much of its beginning and as much
/// of its end.
pub const OUTPUT_KEPT_BYTES: usize = 512 * 1024;

/// How often a device sends what a watched run prints.
pub const LIVE_OUTPUT_EVERY: Duration = Duration::from_millis(50);

/// A check must pass for this long before its alert closes.
pub const PASS_FOR: Duration = Duration::from_secs(120);

/// The most KB numbers an [`UpdatePolicyContent`] excludes, which keeps it
/// within one message.
pub const MAX_EXCLUDED: usize = 5000;

/// How long a signed command is good for. It is signed when it is sent, so
/// this only has to cover the way, and clocks that are a little off.
pub const COMMAND_GOOD_FOR: Duration = Duration::from_secs(5 * 60);

/// WebSocket close codes with a meaning of their own (4000 to 4999 are free
/// for applications).
pub mod close {
    /// The device was archived: do not come back soon.
    pub const REVOKED: u16 = 4001;
    /// The handshake failed.
    pub const REFUSED: u16 = 4002;
    /// The same agent connected again elsewhere.
    pub const SUPERSEDED: u16 = 4003;
    /// The server is stopping.
    pub const GOING_AWAY: u16 = 1001;
}

impl Job {
    /// The messages that carry a job's content: the job, and its parts.
    pub fn split(
        run_id: &str,
        expires_at: i64,
        signature: Vec<u8>,
        content: &[u8],
    ) -> impl Iterator<Item = ServerMessage> {
        let (first, rest) = content.split_at(content.len().min(MAX_PART_BYTES));
        let job = Self {
            run_id: run_id.to_owned(),
            expires_at,
            signature,
            size: content.len() as u64,
            data: first.to_vec(),
        };
        let parts = rest.chunks(MAX_PART_BYTES).enumerate().map(|(i, data)| {
            JobPart {
                run_id: run_id.to_owned(),
                offset: ((i + 1) * MAX_PART_BYTES) as u64,
                data: data.to_vec(),
            }
            .into()
        });
        std::iter::once(job.into()).chain(parts)
    }
}

/// The largest encoded [`JobContent`] a device takes: a script of 1 MB, or a
/// document with several, and all variables.
pub const MAX_JOB_BYTES: u64 = 8 << 20;

/// Puts a job's content together again.
#[derive(Debug)]
pub struct JobContents {
    pub job: Job,
    content: Vec<u8>,
}

impl JobContents {
    /// `None` for one that is too large, or whose first part is longer than
    /// the whole.
    pub fn new(mut job: Job) -> Option<Self> {
        let content = std::mem::take(&mut job.data);
        (job.size <= MAX_JOB_BYTES && content.len() as u64 <= job.size)
            .then_some(Self { job, content })
    }

    /// Adds the next part; false if it is not the next.
    pub fn add(&mut self, part: &JobPart) -> bool {
        let end = self.content.len() as u64;
        let next = part.run_id == self.job.run_id
            && part.offset == end
            && end + part.data.len() as u64 <= self.job.size;
        if next {
            self.content.extend_from_slice(&part.data);
        }
        next
    }

    /// The whole content, once it is.
    pub fn whole(&self) -> Option<&[u8]> {
        (self.content.len() as u64 == self.job.size).then_some(&self.content)
    }
}

macro_rules! bodies {
    ($message:ident, $module:ident: $($body:ident),+) => {
        $(impl From<$body> for $message {
            fn from(body: $body) -> Self {
                Self { body: Some($module::Body::$body(body)) }
            }
        })+

        impl $message {
            /// The binary frame that carries this message.
            pub fn to_frame(&self) -> Vec<u8> {
                self.encode_to_vec()
            }

            /// Reads a frame. A body this version does not know is `None`.
            pub fn from_frame(frame: &[u8]) -> Result<Option<$module::Body>, prost::DecodeError> {
                Self::decode(frame).map(|m| m.body)
            }
        }
    };
}

bodies!(ServerMessage, server_message: Challenge, Welcome, Heartbeat, ServerUrlChanged,
    Policy, Stream, Acknowledge, InventoryWanted, CommandKey, Job, JobPart, CancelRun,
    WatchRuns, OpenTerminal, TerminalData, TerminalSize, TerminalEnd, UpdatePolicy,
    UpdateReportWanted, OpenRemoteSession, ForgetStored, Uninstall, CancelUninstall, Communicator);
bodies!(AgentMessage, agent_message: Hello, Heartbeat, Facts, UpdateProblem, PolicyApplied,
    Records, LiveSamples, InventoryHash, InventoryPart, CommandKeyTrusted, CommandRefused, LiveOutput,
    TerminalTicket, TerminalData, TerminalEnd, PatchingState, UpdateReportHash, UpdateReportPart, RemoteTicket,
    CredentialsKept, UninstallState, RemoteDesktop, GuestsPart, CommunicatorState);

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn messages_round_trip() {
        let facts = Facts {
            host_name: "ws-1".to_owned(),
            os_family: OsFamily::Windows.into(),
            is_virtual: true,
            last_restart: 1_700_000_000,
            ..Facts::default()
        };
        let frame = AgentMessage::from(facts.clone()).to_frame();
        assert_eq!(
            AgentMessage::from_frame(&frame).unwrap(),
            Some(agent_message::Body::Facts(facts))
        );
    }

    #[test]
    fn a_minute_is_small() {
        let minute = Minute {
            at: 1_800_000_000,
            cpu_percent: 12.5,
            cpu_percent_max: 99.9,
            memory_used: 8.1e9,
            memory_used_max: 8.2e9,
            memory_total: 16 << 30,
            swap_used: 1e6,
            swap_total: 4 << 30,
            sent: 1234.5,
            received: 54321.0,
            volumes: vec![
                VolumeUse {
                    name: "C:".into(),
                    used: 1 << 37,
                    total: 1 << 38
                };
                4
            ],
        };
        // Seven days of them fit the queue on the device many times over.
        assert!(minute.encoded_len() < 200, "{}", minute.encoded_len());
    }

    #[test]
    fn an_update_policy_fits_one_message() {
        let content = UpdatePolicyContent {
            settings: "x".repeat(8000),
            excluded: vec![i32::MAX; MAX_EXCLUDED],
        };
        let frame = ServerMessage::from(UpdatePolicy {
            version: u64::MAX,
            expires_at: i64::MAX,
            signature: vec![0; 64],
            content: content.encode_to_vec(),
        })
        .to_frame();
        assert!(frame.len() < MAX_MESSAGE_BYTES, "{}", frame.len());
    }

    #[test]
    fn a_long_job_travels_in_parts() {
        for length in [0, 10, MAX_PART_BYTES, MAX_PART_BYTES + 1, 1 << 20] {
            let content: Vec<u8> = (0..length).map(|i| (i % 251) as u8).collect();
            let mut messages = Job::split("run", 5, vec![1], &content).map(|m| {
                let frame = m.to_frame();
                assert!(frame.len() < MAX_MESSAGE_BYTES);
                ServerMessage::from_frame(&frame).unwrap().unwrap()
            });
            let Some(server_message::Body::Job(job)) = messages.next() else {
                panic!("no job first");
            };
            let mut whole = JobContents::new(job).unwrap();
            for message in messages {
                assert_eq!(whole.whole(), None);
                let server_message::Body::JobPart(part) = message else {
                    panic!("{message:?}");
                };
                assert!(whole.add(&part));
                assert!(!whole.add(&part), "twice");
            }
            assert_eq!(whole.whole(), Some(&*content));
        }
        assert!(
            JobContents::new(Job {
                size: MAX_JOB_BYTES + 1,
                ..Job::default()
            })
            .is_none()
        );
    }

    #[test]
    fn unknown_bodies_are_skipped_and_garbage_is_refused() {
        // Field 200, an empty message: something a newer version may send.
        let frame = [0xc2, 0x0c, 0x00];
        assert_eq!(ServerMessage::from_frame(&frame).unwrap(), None);
        assert!(ServerMessage::from_frame(&[0xff, 0xff]).is_err());
    }
}
