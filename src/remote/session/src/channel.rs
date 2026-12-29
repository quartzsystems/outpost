// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Encryption between viewer and device.
//!
//! Each side makes a fresh X25519 key for every session ([`Half`]). HKDF with
//! SHA-256 derives from the shared secret one ChaCha20-Poly1305 key for each
//! direction and epoch. An epoch lasts as long as both sides are connected
//! without a break; within one, the nonce is a counter that is never sent: a
//! frame that was changed, left out, repeated or moved does not open. An
//! epoch that is not higher than the last is refused, so no nonce is ever used
//! twice with a key, whatever the server says.

use bytes::{BufMut, Bytes, BytesMut};
use chacha20poly1305::{
    ChaCha20Poly1305, KeyInit, Nonce, Tag,
    aead::{AeadInOut, inout::InOutBuf},
};
use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use wire::{
    Message,
    remote::{HEAD_BYTES, sealed_head},
};
use x25519_dalek::{PublicKey, SharedSecret, StaticSecret};
use zeroize::Zeroizing;

pub const KEY_BYTES: usize = 32;
const TAG_BYTES: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("the system's random number generator failed")]
    Random,
    #[error("the other side's key is not a proper one")]
    Key,
    #[error("the server went back to an epoch that was used")]
    Epoch,
    /// Whoever is in between has changed it.
    #[error("something did not arrive as it was sent")]
    Tampered,
    #[error("too much was sent on one connection")]
    UsedUp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Viewer,
    Device,
}

/// One side's key for one session.
pub struct Half {
    secret: StaticSecret,
    public: PublicKey,
}

impl Half {
    pub fn generate() -> Result<Self, Error> {
        let mut bytes = Zeroizing::new([0u8; KEY_BYTES]);
        getrandom::fill(bytes.as_mut()).map_err(|_| Error::Random)?;
        let secret = StaticSecret::from(*bytes);
        let public = PublicKey::from(&secret);
        Ok(Self { secret, public })
    }

    pub fn public(&self) -> [u8; KEY_BYTES] {
        self.public.to_bytes()
    }

    /// Completes the exchange with the other side's public half.
    pub fn agree(&self, side: Side, session_id: &str, other: &[u8]) -> Result<Agreed, Error> {
        let other: [u8; KEY_BYTES] = other.try_into().map_err(|_| Error::Key)?;
        let shared = self.secret.diffie_hellman(&PublicKey::from(other));
        // A key of small order gives the same secret to everybody.
        if !shared.was_contributory() {
            return Err(Error::Key);
        }
        let (viewer, device) = match side {
            Side::Viewer => (self.public(), other),
            Side::Device => (other, self.public()),
        };
        let mut transcript = Sha256::new();
        transcript.update(viewer);
        transcript.update(device);
        transcript.update(session_id.as_bytes());
        Ok(Agreed {
            side,
            shared,
            transcript: transcript.finalize().into(),
            epoch: 0,
        })
    }
}

/// What both sides know once they have exchanged keys.
pub struct Agreed {
    side: Side,
    shared: SharedSecret,
    transcript: [u8; 32],
    /// The last one used; the first is 1.
    epoch: u32,
}

impl Agreed {
    /// This takes the place of what was agreed before. No epoch is used again,
    /// even if both should be the same.
    #[must_use]
    pub fn after(self, before: Option<&Self>) -> Self {
        let epoch = before.map_or(0, |b| b.epoch).max(self.epoch);
        Self { epoch, ..self }
    }

    /// The keys for an epoch, which must be higher than any before.
    pub fn enter(&mut self, epoch: u32) -> Result<(Sealer, Opener), Error> {
        if epoch <= self.epoch {
            return Err(Error::Epoch);
        }
        self.epoch = epoch;
        let to_device = self.direction(b"viewer to device", epoch)?;
        let to_viewer = self.direction(b"device to viewer", epoch)?;
        let (seal, open) = match self.side {
            Side::Viewer => (to_device, to_viewer),
            Side::Device => (to_viewer, to_device),
        };
        Ok((Sealer(seal), Opener(open)))
    }

    fn direction(&self, name: &[u8], epoch: u32) -> Result<Direction, Error> {
        let mut key = Zeroizing::new([0u8; KEY_BYTES]);
        let info = [b"outpost remote session v1 ", name, &epoch.to_be_bytes()].concat();
        Hkdf::<Sha256>::new(Some(&self.transcript), self.shared.as_bytes())
            .expand(&info, key.as_mut())
            .map_err(|_| Error::Key)?;
        Ok(Direction {
            cipher: ChaCha20Poly1305::new((&*key).into()),
            head: sealed_head(epoch),
            epoch,
            counter: 0,
        })
    }
}

struct Direction {
    cipher: ChaCha20Poly1305,
    head: [u8; HEAD_BYTES],
    epoch: u32,
    counter: u64,
}

impl Direction {
    fn nonce(&mut self) -> Result<Nonce, Error> {
        let mut nonce = [0u8; 12];
        nonce[4..].copy_from_slice(&self.counter.to_be_bytes());
        self.counter = self.counter.checked_add(1).ok_or(Error::UsedUp)?;
        Ok(nonce.into())
    }
}

/// Seals what this side says.
pub struct Sealer(Direction);

impl Sealer {
    pub fn epoch(&self) -> u32 {
        self.0.epoch
    }

    /// The frame that carries this message.
    pub fn seal(&mut self, message: &impl Message) -> Result<Bytes, Error> {
        let size = message.encoded_len();
        let mut frame = BytesMut::with_capacity(HEAD_BYTES + size + TAG_BYTES);
        frame.put_slice(&self.0.head);
        // There is as much room as it needs.
        message.encode(&mut frame).map_err(|_| Error::UsedUp)?;
        self.close(frame)
    }

    /// Apart from the above, which is compiled anew for each kind of message,
    /// and in debug builds by crates that are not optimized.
    fn close(&mut self, mut frame: BytesMut) -> Result<Bytes, Error> {
        let nonce = self.0.nonce()?;
        let text = InOutBuf::from(&mut frame[HEAD_BYTES..]);
        let tag = self
            .0
            .cipher
            .encrypt_inout_detached(&nonce, &self.0.head, text)
            .map_err(|_| Error::UsedUp)?;
        frame.put_slice(&tag);
        Ok(frame.freeze())
    }
}

/// Opens what the other side sealed.
pub struct Opener(Direction);

impl Opener {
    pub fn epoch(&self) -> u32 {
        self.0.epoch
    }

    /// Opens what a frame of this epoch carries, the next one in turn. After an error
    /// nothing opens any more: the session has to end.
    pub fn open(&mut self, sealed: Bytes) -> Result<Bytes, Error> {
        let nonce = self.0.nonce()?;
        // Not copied unless somebody else still holds it.
        let mut text = BytesMut::from(sealed);
        let size = text.len().checked_sub(TAG_BYTES).ok_or(Error::Tampered)?;
        let tag = text.split_off(size);
        let tag = Tag::try_from(&tag[..]).map_err(|_| Error::Tampered)?;
        self.0
            .cipher
            .decrypt_inout_detached(&nonce, &self.0.head, InOutBuf::from(&mut text[..]), &tag)
            .map_err(|_| Error::Tampered)?;
        Ok(text.freeze())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use wire::remote::{Frame, Notice};

    use super::*;

    fn pair() -> (Agreed, Agreed) {
        let (viewer, device) = (Half::generate().unwrap(), Half::generate().unwrap());
        (
            viewer
                .agree(Side::Viewer, "session", &device.public())
                .unwrap(),
            device
                .agree(Side::Device, "session", &viewer.public())
                .unwrap(),
        )
    }

    fn say(text: &str) -> Notice {
        Notice { text: text.into() }
    }

    fn sealed(frame: Bytes) -> Bytes {
        match Frame::read(frame).unwrap() {
            Some(Frame::Sealed(_, sealed)) => sealed,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn both_sides_understand_each_other_and_nobody_else_does() {
        let (mut viewer, mut device) = pair();
        for epoch in [1, 2, 9] {
            let (mut v_seal, mut v_open) = viewer.enter(epoch).unwrap();
            let (mut d_seal, mut d_open) = device.enter(epoch).unwrap();
            for i in 0..3 {
                let text = format!("hello {i}");
                let frame = v_seal.seal(&say(&text)).unwrap();
                assert!(!frame.windows(5).any(|w| w == b"hello"));
                let opened = d_open.open(sealed(frame)).unwrap();
                assert_eq!(Notice::decode(opened).unwrap(), say(&text));
                let frame = d_seal.seal(&say(&text)).unwrap();
                assert_eq!(
                    Notice::decode(v_open.open(sealed(frame)).unwrap()).unwrap(),
                    say(&text)
                );
            }
        }
        // A third party, or the same two in another session.
        let (_, mut stranger) = pair();
        let (mut seal, _) = viewer.enter(10).unwrap();
        let frame = sealed(seal.seal(&say("x")).unwrap());
        assert_eq!(
            stranger.enter(10).unwrap().1.open(frame),
            Err(Error::Tampered)
        );
        let (a, b) = (Half::generate().unwrap(), Half::generate().unwrap());
        let mut one = a.agree(Side::Viewer, "one", &b.public()).unwrap();
        let mut two = b.agree(Side::Device, "two", &a.public()).unwrap();
        let frame = sealed(one.enter(1).unwrap().0.seal(&say("x")).unwrap());
        assert_eq!(two.enter(1).unwrap().1.open(frame), Err(Error::Tampered));
    }

    #[test]
    fn changed_repeated_missing_and_moved_frames_do_not_open() {
        let changes: [fn(&mut Vec<Bytes>); 5] = [
            |f| {
                let mut bytes = f[0].to_vec();
                bytes[0] ^= 1;
                f[0] = bytes.into();
            },
            |f| {
                let last = f[0].len() - 1;
                f[0] = f[0].slice(..last);
            },
            |f| f[1] = f[0].clone(),
            |f| {
                f.remove(0);
            },
            |f| f.swap(0, 1),
        ];
        for (i, change) in changes.into_iter().enumerate() {
            let (mut viewer, mut device) = pair();
            let (mut seal, _) = viewer.enter(1).unwrap();
            let mut frames: Vec<Bytes> = ["a", "b", "c"]
                .map(|t| sealed(seal.seal(&say(t)).unwrap()))
                .to_vec();
            change(&mut frames);
            let (_, mut open) = device.enter(1).unwrap();
            let all: Result<Vec<_>, _> = frames.into_iter().map(|f| open.open(f)).collect();
            assert_eq!(all, Err(Error::Tampered), "change {i}");
        }
        let (mut viewer, mut device) = pair();
        let old = sealed(viewer.enter(1).unwrap().0.seal(&say("a")).unwrap());
        assert_eq!(device.enter(2).unwrap().1.open(old), Err(Error::Tampered));
        assert_eq!(
            device
                .enter(3)
                .unwrap()
                .1
                .open(Bytes::from_static(b"short")),
            Err(Error::Tampered)
        );
    }

    #[test]
    fn an_epoch_is_never_entered_twice() {
        let (mut viewer, _) = pair();
        assert_eq!(viewer.enter(0).err(), Some(Error::Epoch));
        viewer.enter(4).unwrap();
        for used in [4, 3, 0] {
            assert_eq!(viewer.enter(used).err(), Some(Error::Epoch));
        }
    }

    #[test]
    fn what_takes_its_place_goes_on_from_there() {
        let (viewer, device) = (Half::generate().unwrap(), Half::generate().unwrap());
        let agree = || {
            let agreed = viewer.agree(Side::Viewer, "session", &device.public());
            agreed.unwrap()
        };
        let mut before = agree();
        before.enter(4).unwrap();
        let mut after = agree().after(Some(&before));
        assert_eq!(after.enter(4).err(), Some(Error::Epoch));
        after.enter(5).unwrap();
        agree().after(None).enter(1).unwrap();
    }

    #[test]
    fn keys_that_are_none_are_refused() {
        let half = Half::generate().unwrap();
        let mut one = [0u8; 32];
        one[0] = 1;
        for bad in [&[0u8; 32][..], &one, &[1; 31]] {
            let agreed = half.agree(Side::Viewer, "session", bad);
            assert_eq!(agreed.err(), Some(Error::Key));
        }
    }
}
