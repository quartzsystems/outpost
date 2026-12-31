// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The units an H.264 stream is made of, byte by byte.

#[cfg(target_os = "macos")]
pub use whole::*;

/// Reading a stream's units one by one, however they are kept apart.
#[cfg(any(target_os = "macos", test))]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod whole {
    /// What a unit begins with in a stream.
    pub const START: [u8; 4] = [0, 0, 0, 1];

    /// A part of a picture that stands alone.
    pub const ALONE: u8 = 5;
    pub const SEQUENCE: u8 = 7;
    pub const PICTURE: u8 = 8;
    pub const DELIMITER: u8 = 9;

    pub fn kind(unit: &[u8]) -> u8 {
        unit.first().map_or(0, |b| b & 0x1f)
    }

    /// The units of a stream that begins each with a mark.
    pub fn split(stream: &[u8]) -> impl Iterator<Item = &[u8]> {
        let mut rest = after_mark(stream);
        std::iter::from_fn(move || {
            let from = rest?;
            let end = from.windows(3).position(|w| w == [0, 0, 1]);
            rest = end.map(|end| &from[end + 3..]);
            let unit = &from[..end.unwrap_or(from.len())];
            // A unit never ends with a zero: those belong to the next mark.
            let length = unit.iter().rposition(|b| *b != 0).map_or(0, |i| i + 1);
            Some(&unit[..length])
        })
        .filter(|unit| !unit.is_empty())
    }

    /// Without its repetition: a driver of NVIDIA's for Linux writes the picture's
    /// parameters twice into one unit, and later once, which is no change.
    pub fn once(unit: &[u8]) -> &[u8] {
        let (first, second) = unit.split_at(unit.len() / 2);
        if first == second { first } else { unit }
    }

    /// The parameters that apply once these have come: a stream may repeat the
    /// picture's without the sequence's, which then stay as they were.
    pub fn applying(known: &[Vec<u8>], new: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
        let mut all = Vec::with_capacity(known.len() + new.len());
        for of in [SEQUENCE, PICTURE] {
            let is = |unit: &&Vec<u8>| kind(unit) == of;
            let from = if new.iter().any(|u| kind(u) == of) {
                &new[..]
            } else {
                known
            };
            all.extend(from.iter().filter(is).cloned());
        }
        all
    }

    fn after_mark(stream: &[u8]) -> Option<&[u8]> {
        let at = stream.windows(3).position(|w| w == [0, 0, 1])?;
        Some(&stream[at + 3..])
    }

    /// The units of a stream that has each one's length before it; `None` if it is
    /// none.
    pub fn with_lengths(mut stream: &[u8]) -> Option<Vec<&[u8]>> {
        let mut units = Vec::new();
        while let Some((length, rest)) = stream.split_first_chunk::<4>() {
            let length = usize::try_from(u32::from_be_bytes(*length)).ok()?;
            let (unit, rest) = rest.split_at_checked(length)?;
            units.push(unit);
            stream = rest;
        }
        stream.is_empty().then_some(units)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_stream_is_read_unit_by_unit() {
            let stream = [
                0, 0, 0, 1, 0x67, 1, 0, 0, 1, 0x68, 2, 0, 0, 0, 1, 0x65, 0, 3,
            ];
            let units: Vec<&[u8]> = split(&stream).collect();
            assert_eq!(units, [&[0x67, 1][..], &[0x68, 2], &[0x65, 0, 3]]);
            assert_eq!(units.iter().map(|u| kind(u)).collect::<Vec<_>>(), [7, 8, 5]);
            assert_eq!(once(&[0x68, 2, 0x68, 2]), [0x68, 2]);
            assert_eq!(once(&[0x68, 2, 0x68]), [0x68, 2, 0x68]);
            assert_eq!(split(&[]).count(), 0);
            assert_eq!(split(&[0x5a; 40]).count(), 0);
            assert_eq!(split(&[0, 0, 1]).count(), 0);
        }

        #[test]
        fn parameters_apply_until_others_come() {
            let (sequence, picture) = (vec![0x67, 1], vec![0x68, 2]);
            let first = applying(&[], vec![sequence.clone(), picture.clone()]);
            assert_eq!(first, [sequence.clone(), picture.clone()]);
            assert_eq!(applying(&first, vec![picture.clone()]), first);
            assert_eq!(applying(&first, Vec::new()), first);
            let other = applying(&first, vec![vec![0x68, 3]]);
            assert_eq!(other, [sequence, vec![0x68, 3]]);
            assert_eq!(
                applying(&other, vec![vec![0x67, 4], picture.clone()]),
                [vec![0x67, 4], picture]
            );
        }

        #[test]
        fn lengths_are_believed_only_as_far_as_there_is_data() {
            let stream = [0, 0, 0, 2, 0x65, 9, 0, 0, 0, 1, 0x41];
            assert_eq!(with_lengths(&stream), Some(vec![&[0x65, 9][..], &[0x41]]));
            assert_eq!(with_lengths(&stream[..5]), None);
            assert_eq!(with_lengths(&[0, 0]), None);
            assert_eq!(with_lengths(&[]), Some(vec![]));
        }
    }
}

/// Has nothing in a unit look like the beginning of another one.
#[cfg(any(target_os = "linux", feature = "openh264"))]
pub fn escape(unit: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(unit.len() + 16);
    let mut zeros = 0;
    for &byte in unit {
        if zeros == 2 && byte <= 3 {
            bytes.push(3);
            zeros = 0;
        }
        zeros = if byte == 0 { zeros + 1 } else { 0 };
        bytes.push(byte);
    }
    bytes
}

#[cfg(feature = "openh264")]
pub use order::Flat;

#[cfg(feature = "openh264")]
mod order {
    use std::{borrow::Cow, io::Cursor};

    use cros_codecs::codec::h264::parser::{Nalu, NaluType, Parser, Sps};

    use super::escape;

    fn unescape(unit: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(unit.len());
        let mut zeros = 0;
        for &byte in unit {
            if zeros == 2 && byte == 3 {
                zeros = 0;
                continue;
            }
            zeros = if byte == 0 { zeros + 1 } else { 0 };
            bytes.push(byte);
        }
        bytes
    }

    /// Where in a slice's header, in bits, its picture's order begins.
    fn place(unit: &[u8], sps: &Sps) -> Option<usize> {
        let bit = |at: usize| Some(unit.get(at / 8)? >> (7 - at % 8) & 1);
        // Where a number ends that begins there: as many bits as there are
        // zeros before it, and one.
        let after = |mut at: usize| {
            let mut zeros = 0;
            while bit(at)? == 0 {
                zeros += 1;
                at += 1;
            }
            Some(at + 1 + zeros)
        };
        // After the byte that says what it is: its first block, its kind and its
        // parameters.
        let at = after(after(after(8)?)?)?;
        let at = at + usize::from(sps.log2_max_frame_num_minus4) + 4;
        let is_key = unit.first()? & 0x1F == 5;
        if is_key { after(at) } else { Some(at) }
    }

    /// Streams whose pictures say in which order they are shown, though it is
    /// the one they come in.
    #[derive(Default)]
    pub struct Flat(Parser);

    impl Flat {
        /// Has all pictures say zero. `OpenH264` holds a picture back if its
        /// number is more than one after the last one's, and never gives back the
        /// room of those it is then asked for, of which there are few. Only
        /// pictures that refer both ways need the numbers; a stream with such
        /// ones stays as it is.
        pub fn read<'a>(&mut self, data: &'a [u8]) -> Cow<'a, [u8]> {
            let mut from = Cursor::new(data);
            let mut whole = Vec::new();
            let mut is_new = false;
            while let Ok(nalu) = Nalu::next(&mut from) {
                let kind = nalu.header.type_;
                // What is wrong with one is for the decoder to say.
                match kind {
                    NaluType::Sps => drop(self.0.parse_sps(&nalu)),
                    NaluType::Pps => drop(self.0.parse_pps(&nalu)),
                    _ => {}
                }
                let bytes = nalu.data.to_vec();
                let new = matches!(kind, NaluType::Slice | NaluType::SliceIdr)
                    .then(|| self.slice(nalu))
                    .flatten();
                is_new |= new.is_some();
                whole.extend(new.unwrap_or(bytes));
            }
            if is_new { whole.into() } else { data.into() }
        }

        fn slice(&self, nalu: Nalu<'_>) -> Option<Vec<u8>> {
            let mut unit = unescape(nalu.as_ref());
            let header = self.0.parse_slice_header(nalu).ok()?.header;
            let sps = &self.0.get_pps(header.pic_parameter_set_id)?.sps;
            if header.pic_order_cnt_lsb == 0
                || header.slice_type.is_b()
                || !sps.frame_mbs_only_flag
                || sps.separate_colour_plane_flag
            {
                return None;
            }
            let at = place(&unit, sps)?;
            let bits = usize::from(sps.log2_max_pic_order_cnt_lsb_minus4) + 4;
            for at in at..at + bits {
                *unit.get_mut(at / 8)? &= !(0x80 >> (at % 8));
            }
            Some([&[0, 0, 0, 1], &escape(&unit)[..]].concat())
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn what_is_escaped_comes_back() {
            let unit = [0x65, 0, 0, 0, 0, 0, 1, 0, 0, 3, 7, 0, 0, 4];
            let escaped = escape(&unit);
            assert!(!escaped.windows(3).any(|w| w[..2] == [0, 0] && w[2] < 3));
            assert_eq!(unescape(&escaped), unit);
        }
    }
}
