// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Remote desktop sessions (`proto/remote.proto`), and how what is said in one
//! travels on a WebSocket: a binary frame is either something for or from the
//! server, or something sealed that it only passes on.

use std::time::Duration;

use prost::Message as _;
use prost::bytes::{BufMut, Bytes, BytesMut};

#[allow(clippy::unwrap_used, clippy::expect_used)]
mod generated {
    include!(concat!(env!("OUT_DIR"), "/outpost.remote.v1.rs"));
}

pub use generated::*;

/// The largest frame on a session's connections.
pub const MAX_FRAME_BYTES: usize = 64 * 1024;
/// How much of a picture goes into one part, well within a frame.
pub const MAX_PART_BYTES: usize = 32 * 1024;
/// The largest text that is passed from one clipboard to the other.
pub const MAX_CLIPBOARD_BYTES: usize = 1024 * 1024;
/// The largest copied picture that is passed on, as PNG.
pub const MAX_PICTURE_BYTES: usize = 20 * 1024 * 1024;
/// The longest text that is typed, in characters.
pub const MAX_TYPED: usize = 10_000;
/// Either side may be gone this long before the session ends.
pub const AWAY_LIMIT: Duration = Duration::from_secs(30);
/// How long a device that restarts for a session has to come back.
pub const RESTART_LIMIT: Duration = Duration::from_secs(10 * 60);
/// A viewer's ticket is good this long, once.
pub const TICKET_GOOD_FOR: Duration = Duration::from_secs(60);

const FOR_SERVER: u8 = 0;
const SEALED: u8 = 1;
/// The kind of frame and the epoch, before what is sealed.
pub const HEAD_BYTES: usize = 5;

/// A frame of a session's connection.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum Frame {
    Relay(relay::Body),
    /// What was sealed in this epoch.
    Sealed(u32, Bytes),
}

/// The frame is none of a session's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Malformed;

impl Frame {
    /// `None` for something newer than this version.
    pub fn read(mut frame: Bytes) -> Result<Option<Self>, Malformed> {
        match frame.first() {
            Some(&FOR_SERVER) => {
                let _ = frame.split_to(1);
                let relay = Relay::decode(frame).map_err(|_| Malformed)?;
                Ok(relay.body.map(Self::Relay))
            }
            Some(&SEALED) if frame.len() > HEAD_BYTES => {
                let epoch = [frame[1], frame[2], frame[3], frame[4]];
                let _ = frame.split_to(HEAD_BYTES);
                Ok(Some(Self::Sealed(u32::from_be_bytes(epoch), frame)))
            }
            _ => Err(Malformed),
        }
    }

    /// The epoch of a sealed frame, without taking it apart.
    pub fn sealed_epoch(frame: &[u8]) -> Option<u32> {
        match frame {
            [SEALED, a, b, c, d, _, ..] => Some(u32::from_be_bytes([*a, *b, *c, *d])),
            _ => None,
        }
    }
}

/// How a sealed frame begins.
pub fn sealed_head(epoch: u32) -> [u8; HEAD_BYTES] {
    let [a, b, c, d] = epoch.to_be_bytes();
    [SEALED, a, b, c, d]
}

impl Relay {
    pub fn to_frame(&self) -> Bytes {
        let mut frame = BytesMut::with_capacity(1 + self.encoded_len());
        frame.put_u8(FOR_SERVER);
        // Only fails without room, and there is as much as it needs.
        let _ = self.encode(&mut frame);
        frame.freeze()
    }
}

/// What a message counts for beside what it carries. Part of the protocol:
/// both sides count, and count the same.
const NAMED: u64 = 256;
const ENDED: u64 = 64;

/// How much of a message is counted by [`BulkSeen`].
trait Counts {
    fn counts(&self) -> u64;
}

macro_rules! counts {
    ($($t:ty: |$m:ident| $counts:expr;)*) => {$(
        impl Counts for $t {
            fn counts(&self) -> u64 {
                let $m = self;
                $counts
            }
        }
    )*};
}

counts! {
    ClipboardPart: |m| m.data.len() as u64;
    BlobPart: |m| m.data.len() as u64;
    FilePiece: |m| m.data.len() as u64;
    FileBegin: |_m| NAMED;
    FileEnd: |_m| ENDED;
    AllSent: |_m| ENDED;
    Folder: |m| {
        let entry = |e: &FolderEntry| (e.name.len() + e.path.len()) as u64 + ENDED;
        ENDED + m.entries.iter().map(entry).sum::<u64>()
    };
}

impl std::fmt::Debug for StoreCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoreCredentials").finish_non_exhaustive()
    }
}

macro_rules! bulk_bytes {
    ($message:ty, $body:ident: $($variant:ident)*) => {
        impl $message {
            /// How much of this is counted by [`BulkSeen`]; 0 for what goes at
            /// once.
            pub fn bulk_bytes(&self) -> u64 {
                match &self.body {
                    $(Some($body::Body::$variant(m)) => m.counts(),)*
                    _ => 0,
                }
            }
        }
    };
}

bulk_bytes!(ViewerMessage, viewer_message:
    ClipboardPart BlobPart FileBegin FilePiece FileEnd AllSent);
bulk_bytes!(DeviceMessage, device_message:
    ClipboardPart BlobPart FileBegin FilePiece FileEnd AllSent Folder);

macro_rules! bodies {
    ($message:ident, $module:ident: $($body:ident),+) => {
        $(impl From<$body> for $message {
            fn from(body: $body) -> Self {
                Self { body: Some($module::Body::$body(body)) }
            }
        })+
    };
}

bodies!(Relay, relay: ViewerHello, ViewerWelcome, UpdateFirst, DeviceKey, Joined, Apart, Ended,
    Ping, Pong, About, Happened, RestartWanted, Restart, Restarting, RestartRefused);
bodies!(ViewerMessage, viewer_message: StartStream, KeyFrameWanted, FrameSeen, TimeAsked,
    PointerMoved, PointerButton, PointerWheel, KeyChanged, ReleaseAll, SecureAttention, SetSwitch,
    ClipboardPart, TypeText, BulkSeen, ScreenshotWanted, BlobPart, ListFolder, StartTransfer,
    FileBegin, FilePiece, FileEnd, AllSent, FileOutcome, GoOnFrom, StopTransfer, Decide,
    StoreCredentials, SendCredentials, ForgetCredentials, ShareStarted, ShareStopped,
    PrintedArrived, DropAsked);
bodies!(DeviceMessage, device_message: Paused, Displays, StreamStarted, FramePart, CursorShape,
    CursorMoved, Time, InputDone, Notice, Usage, Preview, LogonSessions,
    Switches, ClipboardPart, BulkSeen, Abilities, BlobPart, Folder, FileBegin, FilePiece, FileEnd,
    AllSent, FileOutcome, GoOnFrom, StopTransfer, FileExists, CredentialsState, SoundPart,
    ShareEnded, DropTarget);

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn frames_are_told_apart() {
        let relay = Relay::from(Joined { epoch: 3 });
        assert_eq!(
            Frame::read(relay.to_frame()).unwrap(),
            Some(Frame::Relay(relay::Body::Joined(Joined { epoch: 3 })))
        );
        let mut sealed = sealed_head(7).to_vec();
        assert_eq!(Frame::read(sealed.clone().into()), Err(Malformed));
        sealed.push(9);
        assert_eq!(Frame::sealed_epoch(&sealed), Some(7));
        assert_eq!(
            Frame::read(sealed.into()).unwrap(),
            Some(Frame::Sealed(7, Bytes::from_static(&[9])))
        );
        for bad in [&[][..], &[2, 0], &[0, 0xff, 0xff]] {
            assert_eq!(Frame::read(Bytes::copy_from_slice(bad)), Err(Malformed));
            assert_eq!(Frame::sealed_epoch(bad), None);
        }
    }
}
