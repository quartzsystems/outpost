// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What an encoder says about its pictures, bit by bit: drivers write the
//! pictures, and leave this to whoever asks for them.

use cros_codecs::codec::h264::parser::Sps;

use super::va;
use crate::units;

/// The numbers of pictures, and their order, go round after so many bits.
pub const NUMBER_BITS: u32 = 8;
/// What the quantizers of slices are told against.
pub const QUANTIZER: u8 = 26;

/// Bits, the first one highest.
#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    count: usize,
}

impl Bits {
    fn put(&mut self, value: u32, bits: u32) {
        for i in (0..bits).rev() {
            if self.count.is_multiple_of(8) {
                self.bytes.push(0);
            }
            let bit = (value >> i & 1) as u8;
            if let Some(last) = self.bytes.last_mut() {
                *last |= bit << (7 - self.count % 8);
            }
            self.count += 1;
        }
    }

    fn flag(&mut self, on: bool) {
        self.put(on.into(), 1);
    }

    /// Exp-Golomb, `ue(v)`.
    fn number(&mut self, value: u32) {
        let bits = (value + 1).ilog2();
        self.put(0, bits);
        self.put(value + 1, bits + 1);
    }

    fn end(&mut self) {
        self.flag(true);
        while !self.count.is_multiple_of(8) {
            self.flag(false);
        }
    }
}

/// A header as it is in a stream, and how many bits of it count.
pub struct Header {
    pub bytes: Vec<u8>,
    pub bits: u32,
}

/// With its beginning, and without what would look like another one.
fn header(bits: &Bits) -> Header {
    let bytes = [&[0, 0, 0, 1], &units::escape(&bits.bytes)[..]].concat();
    let unused = bits.bytes.len() * 8 - bits.count;
    Header {
        bits: u32::try_from(bytes.len() * 8 - unused).unwrap_or(0),
        bytes,
    }
}

/// What a sequence parameter set says here.
struct Sequence {
    profile: u32,
    constraints: u32,
    level: u8,
    frame_bits: u32,
    order_kind: u32,
    order_bits: u32,
    references: u32,
    gaps: bool,
    blocks: (u32, u32),
    direct: bool,
    crop: (u32, u32),
}

fn sequence(s: &Sequence) -> Header {
    let mut b = Bits::default();
    b.put(0x67, 8);
    b.put(s.profile, 8);
    b.put(s.constraints, 8);
    b.put(s.level.into(), 8);
    b.number(0);
    if s.profile == 100 {
        // 4:2:0 with 8 bits, and nothing special.
        b.number(1);
        b.number(0);
        b.number(0);
        b.put(0, 2);
    }
    b.number(s.frame_bits - 4);
    b.number(s.order_kind);
    if s.order_kind == 0 {
        b.number(s.order_bits - 4);
    }
    b.number(s.references);
    b.flag(s.gaps);
    b.number(s.blocks.0 - 1);
    b.number(s.blocks.1 - 1);
    // Whole frames.
    b.flag(true);
    b.flag(s.direct);
    let crops = s.crop != (0, 0);
    b.flag(crops);
    if crops {
        b.number(0);
        b.number(s.crop.0 / 2);
        b.number(0);
        b.number(s.crop.1 / 2);
    }
    b.flag(true);
    b.put(0, 2);
    // The colors are those of BT.709, from 16 to 235.
    b.flag(true);
    b.put(5, 3);
    b.flag(false);
    b.flag(true);
    b.put(0x01_01_01, 24);
    b.flag(false);
    b.flag(false);
    b.put(0, 2);
    b.flag(false);
    // Each picture can be shown at once: none waits for another.
    b.flag(true);
    b.flag(true);
    b.number(0);
    b.number(0);
    b.number(15);
    b.number(15);
    b.number(0);
    b.number(s.references.max(1));
    b.end();
    header(&b)
}

/// What all pictures have in common.
#[derive(Debug, Clone, Copy)]
pub struct About {
    pub profile: std::ffi::c_int,
    pub level: u8,
    /// Of the video, which has whole blocks of 16 pixels.
    pub blocks: (u32, u32),
    /// Pixels that are too many, at the right and below.
    pub crop: (u32, u32),
}

impl About {
    pub fn new(profile: std::ffi::c_int, (width, height): (u32, u32), frames: u32) -> Self {
        let blocks = (width.div_ceil(16), height.div_ceil(16));
        let all = blocks.0 * blocks.1;
        // The least level that has the size and the speed (table A-1).
        let level = match (all, all * frames) {
            (..=8_192, ..=245_760) => 40,
            (..=8_704, ..=522_240) => 42,
            (..=22_080, ..=589_824) => 50,
            (..=36_864, ..=983_040) => 51,
            _ => 52,
        };
        Self {
            profile,
            level,
            blocks,
            crop: (blocks.0 * 16 - width, blocks.1 * 16 - height),
        }
    }

    pub fn cabac(&self) -> bool {
        self.profile != va::BASELINE
    }

    pub fn is_high(&self) -> bool {
        self.profile == va::HIGH
    }

    /// The sequence parameter set.
    pub fn sequence(&self) -> Header {
        let (profile, constraints) = match self.profile {
            va::HIGH => (100, 0),
            va::MAIN => (77, 0x40),
            _ => (66, 0xC0),
        };
        sequence(&Sequence {
            profile,
            constraints,
            level: self.level,
            frame_bits: NUMBER_BITS,
            order_kind: 0,
            order_bits: NUMBER_BITS,
            references: 1,
            gaps: false,
            blocks: self.blocks,
            direct: true,
            crop: self.crop,
        })
    }

    /// Another's, with what it does not say: which colors there are and that no
    /// picture waits for another. `None` where it says more than can be said
    /// here; then it stays as it is.
    pub fn sequence_like(sps: &Sps) -> Option<Header> {
        let all = [
            sps.constraint_set0_flag,
            sps.constraint_set1_flag,
            sps.constraint_set2_flag,
            sps.constraint_set3_flag,
            sps.constraint_set4_flag,
            sps.constraint_set5_flag,
        ];
        let is_plain = sps.seq_parameter_set_id == 0
            && sps.frame_mbs_only_flag
            && sps.chroma_format_idc == 1
            && sps.bit_depth_luma_minus8 == 0
            && sps.bit_depth_chroma_minus8 == 0
            && !sps.qpprime_y_zero_transform_bypass_flag
            && !sps.seq_scaling_matrix_present_flag
            && [66, 77, 100].contains(&sps.profile_idc)
            && [0, 2].contains(&sps.pic_order_cnt_type)
            && (sps.frame_crop_left_offset, sps.frame_crop_top_offset) == (0, 0);
        is_plain.then(|| {
            sequence(&Sequence {
                profile: sps.profile_idc.into(),
                constraints: (0..).zip(all).map(|(i, on)| u32::from(on) << (7 - i)).sum(),
                level: sps.level_idc as u8,
                frame_bits: u32::from(sps.log2_max_frame_num_minus4) + 4,
                order_kind: sps.pic_order_cnt_type.into(),
                order_bits: u32::from(sps.log2_max_pic_order_cnt_lsb_minus4) + 4,
                references: sps.max_num_ref_frames.into(),
                gaps: sps.gaps_in_frame_num_value_allowed_flag,
                blocks: (
                    u32::from(sps.pic_width_in_mbs_minus1) + 1,
                    u32::from(sps.pic_height_in_map_units_minus1) + 1,
                ),
                direct: sps.direct_8x8_inference_flag,
                crop: (
                    sps.frame_crop_right_offset * 2,
                    sps.frame_crop_bottom_offset * 2,
                ),
            })
        })
    }

    /// The picture parameter set.
    pub fn picture(&self) -> Header {
        let mut b = Bits::default();
        b.put(0x68, 8);
        b.number(0);
        b.number(0);
        b.flag(self.cabac());
        b.flag(false);
        b.number(0);
        b.number(0);
        b.number(0);
        b.put(0, 3);
        b.number(0);
        b.number(0);
        b.number(0);
        b.flag(true);
        b.put(0, 2);
        if self.is_high() {
            b.flag(true);
            b.flag(false);
            b.number(0);
        }
        b.end();
        header(&b)
    }

    /// The header of a picture's only slice.
    pub fn slice(&self, key: bool, frame: u16, order: u16, idr: u16) -> Header {
        let mut b = Bits::default();
        b.put(if key { 0x65 } else { 0x61 }, 8);
        b.number(0);
        b.number(if key { 7 } else { 5 });
        b.number(0);
        b.put(frame.into(), NUMBER_BITS);
        if key {
            b.number(idr.into());
        }
        b.put(order.into(), NUMBER_BITS);
        if !key {
            b.put(0, 2);
        }
        // What becomes of the references: the usual.
        b.put(0, if key { 2 } else { 1 });
        if !key && self.cabac() {
            b.number(0);
        }
        b.number(0);
        b.number(0);
        b.number(0);
        b.number(0);
        header(&b)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::io::Cursor;

    use cros_codecs::codec::h264::parser::{Nalu, Parser, SliceType};

    use super::*;

    fn nalu(bytes: &[u8]) -> Nalu<'_> {
        Nalu::next(&mut Cursor::new(bytes)).unwrap()
    }

    #[test]
    fn others_read_what_is_written() {
        for (profile, number) in [(va::HIGH, 100), (va::MAIN, 77), (va::BASELINE, 66)] {
            let about = About::new(profile, (1366, 768), 30);
            let mut parser = Parser::default();
            let sequence = about.sequence().bytes;
            let sps = parser.parse_sps(&nalu(&sequence)).unwrap();
            assert_eq!(sps.profile_idc, number);
            assert_eq!(sps.level_idc as u8, 40);
            assert_eq!(sps.max_num_ref_frames, 1);
            let shown = sps.visible_rectangle();
            assert_eq!((shown.max.x, shown.max.y), (1366, 768));
            assert_eq!(sps.max_num_order_frames(), 0);
            // Written once more it is the same.
            let again = About::sequence_like(sps).unwrap();
            assert_eq!(again.bytes, sequence);
            let picture = about.picture().bytes;
            let pps = parser.parse_pps(&nalu(&picture)).unwrap();
            assert_eq!(pps.entropy_coding_mode_flag, about.cabac());
            assert_eq!(pps.transform_8x8_mode_flag, about.is_high());
            for (key, frame, order, idr) in [(true, 0, 0, 7), (false, 255, 254, 0)] {
                let header = about.slice(key, frame, order, idr);
                let mut bytes = header.bytes.clone();
                bytes.extend([0x80; 8]);
                let slice = parser.parse_slice_header(nalu(&bytes)).unwrap().header;
                assert_eq!(slice.frame_num, frame);
                assert_eq!(slice.pic_order_cnt_lsb, order);
                assert_eq!(slice.idr_pic_id, idr);
                let kind = if key { SliceType::I } else { SliceType::P };
                assert_eq!(slice.slice_type, kind);
                // Without the beginning and what was put between.
                let escapes = slice.n_emulation_prevention_bytes * 8;
                assert_eq!(slice.header_bit_size + 32 + escapes, header.bits as usize);
            }
        }
    }

    #[test]
    fn nothing_in_a_header_looks_like_a_beginning() {
        let mut bits = Bits::default();
        for byte in [0, 0, 1, 0, 0, 0, 0, 3] {
            bits.put(byte, 8);
        }
        let header = header(&bits);
        assert_eq!(header.bytes[4..], [0, 0, 3, 1, 0, 0, 3, 0, 0, 3, 3]);
        assert_eq!(header.bits, 15 * 8);
    }

    #[test]
    fn the_level_fits_the_size_and_the_speed() {
        let level = |w, h, f| About::new(va::HIGH, (w, h), f).level;
        assert_eq!(level(1920, 1080, 30), 40);
        assert_eq!(level(1920, 1080, 60), 42);
        assert_eq!(level(2560, 1440, 60), 51);
        assert_eq!(level(3840, 2160, 60), 52);
    }
}
