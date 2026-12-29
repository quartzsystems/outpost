// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Copied text on its way, cut in parts like pictures.

use bytes::{Bytes, BytesMut};
use wire::remote::{ClipboardPart, MAX_CLIPBOARD_BYTES, MAX_PART_BYTES};

/// The parts of a text, in order; none of one that is empty or too large.
pub fn cut(text: String) -> impl Iterator<Item = ClipboardPart> {
    let fits = (1..=MAX_CLIPBOARD_BYTES).contains(&text.len());
    let mut rest = if fits {
        Bytes::from(text)
    } else {
        Bytes::new()
    };
    let size = u32::try_from(rest.len()).unwrap_or(0);
    let mut offset = 0;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let data = rest.split_to(rest.len().min(MAX_PART_BYTES));
        let part = ClipboardPart { offset, size, data };
        offset += u32::try_from(part.data.len()).unwrap_or(0);
        Some(part)
    })
}

/// Puts texts together. A new one takes the place of one that is not whole.
#[derive(Debug, Default)]
pub struct Texts(BytesMut);

impl Texts {
    /// Adds the next part; the text, once it is whole. Parts that do not fit
    /// are dropped, with what they were to be a part of.
    pub fn add(&mut self, part: &ClipboardPart) -> Option<String> {
        let size = part.size as usize;
        if part.offset == 0 {
            self.0 = BytesMut::new();
        }
        let end = self.0.len() + part.data.len();
        if self.0.len() != part.offset as usize || end > size || size > MAX_CLIPBOARD_BYTES {
            self.0 = BytesMut::new();
            return None;
        }
        self.0.extend_from_slice(&part.data);
        if end < size || size == 0 {
            return None;
        }
        String::from_utf8(std::mem::take(&mut self.0).into()).ok()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn texts_arrive_whole() {
        let mut texts = Texts::default();
        for size in [1, MAX_PART_BYTES + 1, MAX_CLIPBOARD_BYTES] {
            // Cut in the middle of a letter, too.
            let text: String = std::iter::repeat_n("aé€", size)
                .flat_map(str::chars)
                .collect();
            let end = (0..=size)
                .rev()
                .find(|i| text.is_char_boundary(*i))
                .unwrap();
            let text = text[..end.max(1)].to_owned();
            let parts: Vec<_> = cut(text.clone()).collect();
            let (last, others) = parts.split_last().unwrap();
            assert!(others.iter().all(|p| texts.add(p).is_none()));
            assert_eq!(texts.add(last), Some(text));
        }
    }

    #[test]
    fn what_does_not_fit_is_dropped() {
        assert_eq!(cut(String::new()).count(), 0);
        assert_eq!(cut("a".repeat(MAX_CLIPBOARD_BYTES + 1)).count(), 0);
        let mut texts = Texts::default();
        let parts: Vec<_> = cut("a".repeat(2 * MAX_PART_BYTES)).collect();
        assert_eq!(texts.add(&parts[1]), None);
        assert_eq!(texts.add(&parts[0]), None);
        // Another begins before it is whole.
        let other = cut("b".into()).next().unwrap();
        assert_eq!(texts.add(&other).as_deref(), Some("b"));
        assert_eq!(texts.add(&parts[1]), None);
        let huge = ClipboardPart {
            size: u32::MAX,
            ..parts[0].clone()
        };
        assert_eq!(texts.add(&huge), None);
        let broken = ClipboardPart {
            offset: 0,
            size: 1,
            data: vec![0xff].into(),
        };
        assert_eq!(texts.add(&broken), None);
    }
}
