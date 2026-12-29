// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What arrives whole or not at all, cut in parts: pictures and printed pages.

use bytes::{Bytes, BytesMut};
use wire::remote::{BlobPart, MAX_PART_BYTES, MAX_PICTURE_BYTES, blob_part::Kind};

/// One that is whole.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Blob {
    pub kind: Kind,
    /// Which one of its kind.
    pub number: u32,
    /// For people, of printed pages.
    pub name: String,
    pub pages: u32,
    pub data: Bytes,
}

/// Nobody keeps more than this of one that is not whole.
const fn most(kind: Kind) -> u64 {
    match kind {
        Kind::Unspecified => 0,
        Kind::ClipboardPicture => MAX_PICTURE_BYTES as u64,
        Kind::Screenshot => 512 << 20,
        Kind::Printed => 1 << 30,
    }
}

impl Blob {
    /// Whether it can be sent at all.
    pub fn fits(&self) -> bool {
        (1..=most(self.kind)).contains(&(self.data.len() as u64))
    }

    /// Its parts, in order; none of one that is empty or too large.
    pub fn cut(self) -> impl Iterator<Item = BlobPart> {
        let size = self.data.len() as u64;
        let mut rest = if size <= most(self.kind) {
            self.data
        } else {
            Bytes::new()
        };
        let mut offset = 0;
        let (kind, number, pages, name) = (self.kind.into(), self.number, self.pages, self.name);
        std::iter::from_fn(move || {
            if rest.is_empty() {
                return None;
            }
            let data = rest.split_to(rest.len().min(MAX_PART_BYTES));
            let part = BlobPart {
                kind,
                number,
                size,
                offset,
                name: name.clone(),
                pages,
                data,
            };
            offset += part.data.len() as u64;
            Some(part)
        })
    }
}

/// Puts them together, one of each kind at a time.
#[derive(Debug, Default)]
pub struct Blobs([BytesMut; 4]);

impl Blobs {
    /// Adds the next part; all of it, once it is whole. Parts that do not fit
    /// are dropped, with what they were to be a part of.
    pub fn add(&mut self, part: BlobPart) -> Option<Blob> {
        let kind = part.kind();
        let so_far = &mut self.0[kind as usize];
        if part.offset == 0 {
            *so_far = BytesMut::new();
        }
        let end = (so_far.len() + part.data.len()) as u64;
        let size = part.size;
        if so_far.len() as u64 != part.offset || end > size || size > most(kind) {
            *so_far = BytesMut::new();
            return None;
        }
        so_far.extend_from_slice(&part.data);
        (end == size && size > 0).then(|| Blob {
            kind,
            number: part.number,
            name: part.name,
            pages: part.pages,
            data: std::mem::take(so_far).freeze(),
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn blob(kind: Kind, size: usize) -> Blob {
        Blob {
            kind,
            number: 7,
            name: "a page".into(),
            pages: 2,
            data: (0..size).map(|i| (i % 251) as u8).collect(),
        }
    }

    #[test]
    fn they_arrive_whole_and_beside_each_other() {
        let mut blobs = Blobs::default();
        let one = blob(Kind::Screenshot, 3 * MAX_PART_BYTES + 1);
        let other = blob(Kind::Printed, 2 * MAX_PART_BYTES);
        let mut parts: Vec<_> = one.clone().cut().collect();
        let last = parts.pop().unwrap();
        for part in parts {
            assert_eq!(blobs.add(part), None);
        }
        let mut whole = other.clone().cut().filter_map(|p| blobs.add(p));
        assert_eq!(whole.next(), Some(other));
        assert_eq!(blobs.add(last), Some(one));
    }

    #[test]
    fn what_does_not_fit_is_dropped() {
        let mut blobs = Blobs::default();
        let parts: Vec<_> = blob(Kind::Printed, 2 * MAX_PART_BYTES).cut().collect();
        assert_eq!(blobs.add(parts[1].clone()), None);
        assert_eq!(blobs.add(parts[0].clone()), None);
        let small = blob(Kind::Printed, 1);
        assert_eq!(small.clone().cut().find_map(|p| blobs.add(p)), Some(small));
        assert_eq!(blobs.add(parts[1].clone()), None);
        let huge = BlobPart {
            size: u64::MAX,
            ..parts[0].clone()
        };
        assert_eq!(blobs.add(huge), None);
        assert_eq!(blob(Kind::ClipboardPicture, 0).cut().count(), 0);
        assert_eq!(blob(Kind::Unspecified, 1).cut().count(), 0);
        let large = blob(Kind::ClipboardPicture, MAX_PICTURE_BYTES + 1);
        assert_eq!(large.cut().count(), 0);
    }
}
