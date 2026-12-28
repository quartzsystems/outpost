// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The messages agents and the server exchange (`proto/agent.proto`), and the
//! numbers both sides must agree on.

use std::time::Duration;

pub use prost::Message;

#[allow(clippy::unwrap_used, clippy::expect_used)]
mod generated {
    include!(concat!(env!("OUT_DIR"), "/outpost.agent.v1.rs"));
}

pub use generated::*;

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

/// A check must pass for this long before its alert closes.
pub const PASS_FOR: Duration = Duration::from_secs(120);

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
    Policy, Stream, Acknowledge, InventoryWanted, CommandKey);
bodies!(AgentMessage, agent_message: Hello, Heartbeat, Facts, UpdateProblem, PolicyApplied,
    Records, LiveSamples, InventoryHash, InventoryPart, CommandKeyTrusted, CommandRefused);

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
    fn unknown_bodies_are_skipped_and_garbage_is_refused() {
        // Field 200, an empty message: something a newer version may send.
        let frame = [0xc2, 0x0c, 0x00];
        assert_eq!(ServerMessage::from_frame(&frame).unwrap(), None);
        assert!(ServerMessage::from_frame(&[0xff, 0xff]).is_err());
    }
}
