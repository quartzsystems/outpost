// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The units an H.264 stream is made of, byte by byte.

/// Has nothing in a unit look like the beginning of another one.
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
