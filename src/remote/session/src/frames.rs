// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Pictures on their way: cut in parts, so that the cursor and answers get
//! through between them, and put together again.

use bytes::{Bytes, BytesMut};
use wire::remote::{FramePart, FrameTimes, MAX_PART_BYTES};

/// The largest picture a viewer takes: 8K, uncompressed.
const MAX_FRAME: u32 = 7680 * 4320 * 4 + 4096;

/// A whole encoded picture.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub display: u32,
    pub number: u64,
    pub key: bool,
    pub data: Bytes,
    pub times: FrameTimes,
}

impl Frame {
    /// The parts, in order; the last has the times. `None` for one that is
    /// empty or too large.
    pub fn cut(self) -> Option<impl Iterator<Item = FramePart>> {
        let size = u32::try_from(self.data.len()).ok();
        let size = size.filter(|s| (1..=MAX_FRAME).contains(s))?;
        let mut rest = self.data;
        let mut offset = 0u32;
        let mut times = Some(self.times);
        Some(std::iter::from_fn(move || {
            if rest.is_empty() {
                return None;
            }
            let data = rest.split_to(rest.len().min(MAX_PART_BYTES));
            let part = FramePart {
                display: self.display,
                number: self.number,
                offset,
                size,
                key: self.key,
                times: if rest.is_empty() { times.take() } else { None },
                data,
            };
            offset += u32::try_from(part.data.len()).unwrap_or(0);
            Some(part)
        }))
    }
}

/// Parts that do not make up a picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the parts of a picture do not fit together")]
pub struct Misfit;

/// Puts one display's pictures together.
#[derive(Debug, Default)]
pub struct Assembler {
    coming: Option<(u64, BytesMut)>,
}

impl Assembler {
    /// Adds the next part; the picture, once it is whole. Parts of one that
    /// was given up before its end are dropped.
    pub fn add(&mut self, part: FramePart) -> Result<Option<Frame>, Misfit> {
        if part.size > MAX_FRAME || part.data.is_empty() {
            return Err(Misfit);
        }
        if part.offset == 0 {
            // In one piece: nothing to put together.
            if part.data.len() == part.size as usize {
                self.coming = None;
                return finish(part.data.clone(), part).map(Some);
            }
            // Grows as parts come, not to what somebody says it will be.
            self.coming = Some((part.number, BytesMut::new()));
        }
        let (number, data) = self.coming.as_mut().ok_or(Misfit)?;
        let end = data.len() + part.data.len();
        if *number != part.number || data.len() != part.offset as usize || end > part.size as usize
        {
            return Err(Misfit);
        }
        data.extend_from_slice(&part.data);
        if end < part.size as usize {
            return Ok(None);
        }
        let data = self.coming.take().map(|(_, d)| d.freeze());
        finish(data.unwrap_or_default(), part).map(Some)
    }
}

fn finish(data: Bytes, last: FramePart) -> Result<Frame, Misfit> {
    Ok(Frame {
        display: last.display,
        number: last.number,
        key: last.key,
        data,
        times: last.times.ok_or(Misfit)?,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn frame(number: u64, size: usize) -> Frame {
        Frame {
            display: 1,
            number,
            key: number == 1,
            data: (0..size).map(|i| (i % 251) as u8).collect(),
            times: FrameTimes {
                captured_us: 5,
                ..FrameTimes::default()
            },
        }
    }

    #[test]
    fn frames_arrive_whole() {
        let mut assembler = Assembler::default();
        for (number, size) in [1, MAX_PART_BYTES, MAX_PART_BYTES + 1, 1 << 20]
            .into_iter()
            .enumerate()
        {
            let sent = frame(number as u64, size);
            let parts: Vec<_> = sent.clone().cut().unwrap().collect();
            assert_eq!(parts.len(), size.div_ceil(MAX_PART_BYTES));
            let mut whole = None;
            for part in parts {
                assert_eq!(whole, None);
                whole = assembler.add(part).unwrap();
            }
            assert_eq!(whole, Some(sent));
        }
        assert!(frame(1, 0).cut().is_none());
    }

    #[test]
    fn parts_that_do_not_fit_are_refused() {
        let parts: Vec<_> = frame(1, 3 * MAX_PART_BYTES).cut().unwrap().collect();
        let mut a = Assembler::default();
        assert_eq!(a.add(parts[1].clone()), Err(Misfit));
        a.add(parts[0].clone()).unwrap();
        assert_eq!(a.add(parts[2].clone()), Err(Misfit));
        let other = FramePart {
            number: 2,
            ..parts[1].clone()
        };
        assert_eq!(a.add(other), Err(Misfit));
        let huge = FramePart {
            size: u32::MAX,
            ..parts[0].clone()
        };
        assert_eq!(a.add(huge), Err(Misfit));
        // One given up, then the next.
        a.add(parts[0].clone()).unwrap();
        let next = frame(2, 10).cut().unwrap().next().unwrap();
        assert_eq!(a.add(next).unwrap().unwrap().number, 2);
    }
}
