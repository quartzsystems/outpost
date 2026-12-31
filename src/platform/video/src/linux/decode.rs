// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! H.264 read by a graphics adapter, which has to be told what is in the
//! stream. It takes what encoders make for a session: whole frames, each
//! shown as it comes. Whatever else there may be in a stream is refused, and
//! the software decoder has it.

use std::{ffi::c_int, io::Cursor, rc::Rc, sync::Arc};

use capture::Pixels;
use cros_codecs::codec::h264::parser::{
    Nalu, NaluType, Parser, Pps, RefPicListModification, Slice, SliceHeader, Sps,
};

use super::va::{self, Context, Display, Reference, kind};
use crate::{Decoder, Error, color};

/// Nobody makes smaller ones, and drivers differ on them.
const LEAST: u32 = 64;

fn no(what: impl Into<String>) -> Error {
    Error(format!("decoding H.264: {}", what.into()))
}

pub fn decoder(width: u32, height: u32) -> Result<Box<dyn Decoder>, Error> {
    let mut why = no("no graphics adapter does it");
    if width < LEAST || height < LEAST {
        return Err(why);
    }
    for node in va::nodes() {
        match Display::open(&node) {
            Ok(display) if display.has(va::HIGH, va::DECODE) => {
                return Ok(Box::new(Adapter {
                    name: display.vendor(),
                    display,
                    size: (width, height),
                    parser: Parser::default(),
                    stream: None,
                }));
            }
            Ok(_) => {}
            Err(e) => why = e,
        }
    }
    Err(why)
}

struct Adapter {
    name: String,
    display: Display,
    /// Of what is shown, which may be less than the video has.
    size: (u32, u32),
    parser: Parser,
    stream: Option<Stream>,
}

/// A picture that others may refer to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Kept {
    /// Which of the context's.
    picture: usize,
    frame: u32,
    top: i32,
    bottom: i32,
}

/// All since a picture that began with other parameters.
struct Stream {
    sps: Rc<Sps>,
    context: Context,
    kept: Vec<Kept>,
    /// Of the last picture that was kept.
    frame: u32,
    order: (i32, i32),
    /// Rounds of the pictures' numbers, for their order.
    rounds: u32,
    before: u32,
}

/// Whether pictures with either can go into the same context.
fn is_same(a: &Sps, b: &Sps) -> bool {
    a.pic_width_in_mbs_minus1 == b.pic_width_in_mbs_minus1
        && a.pic_height_in_map_units_minus1 == b.pic_height_in_map_units_minus1
        && a.max_num_ref_frames == b.max_num_ref_frames
        && a.profile_idc == b.profile_idc
}

fn profile(sps: &Sps) -> Result<c_int, Error> {
    match sps.profile_idc {
        66 => Ok(va::BASELINE),
        77 => Ok(va::MAIN),
        100 => Ok(va::HIGH),
        other => Err(no(format!("profile {other}"))),
    }
}

/// The numbers a picture is ordered by.
fn order(stream: &Stream, h: &SliceHeader, is_key: bool, is_kept: bool) -> Result<Order, Error> {
    let sps = &stream.sps;
    let frame = i64::from(h.frame_num);
    match sps.pic_order_cnt_type {
        0 => {
            let round = 1i32 << (sps.log2_max_pic_order_cnt_lsb_minus4 + 4);
            let (high, low) = if is_key { (0, 0) } else { stream.order };
            let now = i32::from(h.pic_order_cnt_lsb);
            let high = if now < low && low - now >= round / 2 {
                high + round
            } else if now > low && now - low > round / 2 {
                high - round
            } else {
                high
            };
            let top = high + now;
            Ok(Order {
                top,
                bottom: top + h.delta_pic_order_cnt_bottom,
                order: (high, now),
                rounds: 0,
            })
        }
        2 => {
            let wraps = !is_key && stream.before > u32::from(h.frame_num);
            let rounds = if is_key {
                0
            } else {
                stream.rounds + u32::from(wraps)
            };
            let all = i64::from(rounds) * i64::from(sps.max_frame_num()) + frame;
            let top = i32::try_from(all * 2 - i64::from(!is_kept));
            let top = top.map_err(|_| no("too many pictures"))?;
            Ok(Order {
                top,
                bottom: top,
                order: (0, 0),
                rounds,
            })
        }
        other => Err(no(format!("order {other}"))),
    }
}

struct Order {
    top: i32,
    bottom: i32,
    order: (i32, i32),
    rounds: u32,
}

/// Which pictures a slice refers to, nearest first unless it says otherwise.
fn list(kept: &[Kept], h: &SliceHeader, round: u32) -> Result<Vec<Kept>, Error> {
    let number = |k: &Kept| picture_number(k.frame, h, round);
    let mut all = kept.to_vec();
    all.sort_by_key(|k| std::cmp::Reverse(number(k)));
    let count = usize::from(h.num_ref_idx_l0_active_minus1) + 1;
    if h.ref_pic_list_modification_flag_l0 {
        all = reorder(all, &h.ref_pic_list_modification_l0, h, round, count)?;
    }
    all.truncate(count);
    if all.is_empty() {
        return Err(no("nothing it refers to is there"));
    }
    Ok(all)
}

fn picture_number(frame: u32, h: &SliceHeader, round: u32) -> i64 {
    let ahead = frame > u32::from(h.frame_num);
    i64::from(frame) - if ahead { i64::from(round) } else { 0 }
}

fn reorder(
    mut all: Vec<Kept>,
    how: &[RefPicListModification],
    h: &SliceHeader,
    round: u32,
    count: usize,
) -> Result<Vec<Kept>, Error> {
    let now = i64::from(h.frame_num);
    let mut at = now;
    for (place, one) in how.iter().enumerate() {
        let far = i64::from(one.abs_diff_pic_num_minus1) + 1;
        at = match one.modification_of_pic_nums_idc {
            0 => (at - far).rem_euclid(round.into()),
            1 => (at + far).rem_euclid(round.into()),
            3 => break,
            other => return Err(no(format!("a reference of kind {other}"))),
        };
        let number = if at > now { at - i64::from(round) } else { at };
        let is_it = |k: &Kept| picture_number(k.frame, h, round) == number;
        let found = all.iter().copied().find(is_it);
        let found = found.ok_or_else(|| no("a reference is missing"))?;
        if place >= count {
            return Err(no("too many references"));
        }
        // It goes there, and is not a second time after it.
        all.insert(place, found);
        let mut i = 0;
        all.retain(|k| {
            i += 1;
            i <= place + 1 || !is_it(k)
        });
    }
    Ok(all)
}

/// What stays for the pictures after this one.
fn keep(
    kept: &mut Vec<Kept>,
    now: Kept,
    sps: &Sps,
    h: &SliceHeader,
    key: bool,
) -> Result<(), Error> {
    let round = sps.max_frame_num();
    let marking = &h.dec_ref_pic_marking;
    if key {
        kept.clear();
        if marking.long_term_reference_flag {
            return Err(no("a reference for long"));
        }
    } else if marking.adaptive_ref_pic_marking_mode_flag {
        for one in &marking.inner {
            match one.memory_management_control_operation {
                0 => break,
                1 => {
                    let far = i64::from(one.difference_of_pic_nums_minus1) + 1;
                    let number = i64::from(h.frame_num) - far;
                    kept.retain(|k| picture_number(k.frame, h, round) != number);
                }
                other => return Err(no(format!("marking {other}"))),
            }
        }
    }
    let most = usize::from(sps.max_num_ref_frames).max(1);
    while kept.len() >= most {
        let oldest = (0..kept.len()).min_by_key(|i| picture_number(kept[*i].frame, h, round));
        kept.remove(oldest.unwrap_or(0));
    }
    kept.push(now);
    Ok(())
}

/// Lists are written from the corner on, and read row by row.
fn from_zigzag<const N: usize>(from: &[u8; N], side: usize) -> [u8; N] {
    let mut to = [0; N];
    let mut places: Vec<(usize, usize)> = (0..N).map(|i| (i % side, i / side)).collect();
    places.sort_by_key(|&(x, y)| (x + y, if (x + y) % 2 == 0 { x } else { y }));
    for (value, (x, y)) in from.iter().zip(places) {
        to[y * side + x] = *value;
    }
    to
}

fn matrix(pps: &Pps) -> va::Matrix {
    let small = pps.scaling_lists_4x4.each_ref();
    let [first, second, ..] = &pps.scaling_lists_8x8;
    va::Matrix {
        small: small.map(|l| from_zigzag(l, 4)),
        large: [first, second].map(|l| from_zigzag(l, 8)),
        reserved: [0; va::LOW],
    }
}

fn about_slice(
    slice: &Slice<'_>,
    pps: &Pps,
    references: &[Reference],
) -> Result<va::DecSlice, Error> {
    let h = &slice.header;
    let mut lists = [[Reference::NO; 32]; 2];
    for (to, from) in lists[0].iter_mut().zip(references) {
        *to = *from;
    }
    let mut weights = [va::Weights::NO; 2];
    let table = &h.pred_weight_table;
    if pps.weighted_pred_flag && h.slice_type.is_p() {
        let w = &mut weights[0];
        (w.light, w.color) = (1, 1);
        w.light_weight = table.luma_weight_l0;
        w.light_offset = table.luma_offset_l0.map(i16::from);
        w.color_weight = table.chroma_weight_l0;
        w.color_offset = table.chroma_offset_l0.map(|o| o.map(i16::from));
    }
    let too_much = |_| no("a slice too large");
    Ok(va::DecSlice {
        size: u32::try_from(slice.nalu.size).map_err(too_much)?,
        offset: 0,
        // All of it.
        flag: 0,
        bit_offset: u16::try_from(h.header_bit_size).map_err(too_much)?,
        first: u16::try_from(h.first_mb_in_slice).map_err(too_much)?,
        kind: if h.slice_type.is_p() { 0 } else { 2 },
        direct_spatial: 0,
        references_less_one: [
            if h.slice_type.is_p() {
                h.num_ref_idx_l0_active_minus1
            } else {
                0
            },
            0,
        ],
        cabac: h.cabac_init_idc,
        quantizer: h.slice_qp_delta,
        no_deblocking: h.disable_deblocking_filter_idc,
        alpha: h.slice_alpha_c0_offset_div2,
        beta: h.slice_beta_offset_div2,
        lists,
        denominators: [table.luma_log2_weight_denom, table.chroma_log2_weight_denom],
        weights,
        reserved: [0; va::LOW],
    })
}

fn about_picture(
    (sps, pps): (&Sps, &Pps),
    h: &SliceHeader,
    now: Reference,
    kept: &[Reference],
    is_kept: bool,
) -> va::DecPicture {
    let mut references = [Reference::NO; 16];
    for (to, from) in references.iter_mut().zip(kept) {
        *to = *from;
    }
    let flag = |on: bool, at: u32| u32::from(on) << at;
    va::DecPicture {
        now,
        references,
        width_less_one: sps.pic_width_in_mbs_minus1,
        height_less_one: sps.pic_height_in_map_units_minus1,
        depth_light: 0,
        depth_color: 0,
        most_references: sps.max_num_ref_frames,
        sequence: 1
            | flag(sps.gaps_in_frame_num_value_allowed_flag, 3)
            | 1 << 4
            | flag(sps.direct_8x8_inference_flag, 6)
            // As of level 3.1, by the standard.
            | flag(sps.level_idc as u8 >= 31, 7)
            | u32::from(sps.log2_max_frame_num_minus4) << 8
            | u32::from(sps.pic_order_cnt_type) << 12
            | u32::from(sps.log2_max_pic_order_cnt_lsb_minus4) << 14
            | flag(sps.delta_pic_order_always_zero_flag, 18),
        groups: [0; 2],
        groups_rate: 0,
        quantizer: pps.pic_init_qp_minus26,
        quantizer_switch: pps.pic_init_qs_minus26,
        color_offsets: [
            pps.chroma_qp_index_offset,
            pps.second_chroma_qp_index_offset,
        ],
        fields: flag(pps.entropy_coding_mode_flag, 0)
            | flag(pps.weighted_pred_flag, 1)
            | u32::from(pps.weighted_bipred_idc) << 2
            | flag(pps.transform_8x8_mode_flag, 4)
            | flag(pps.constrained_intra_pred_flag, 6)
            | flag(pps.bottom_field_pic_order_in_frame_present_flag, 7)
            | flag(pps.deblocking_filter_control_present_flag, 8)
            | flag(pps.redundant_pic_cnt_present_flag, 9)
            | flag(is_kept, 10),
        frame: h.frame_num,
        reserved: [0; va::MEDIUM],
    }
}

impl Stream {
    fn new(display: &Display, sps: Rc<Sps>, size: (u32, u32)) -> Result<Self, Error> {
        if !sps.frame_mbs_only_flag || sps.chroma_format_idc != 1 || sps.bit_depth_luma_minus8 != 0
        {
            return Err(no("it is not of whole frames with 8 bits"));
        }
        let coded = (
            (u32::from(sps.pic_width_in_mbs_minus1) + 1) * 16,
            (u32::from(sps.pic_height_in_map_units_minus1) + 1) * 16,
        );
        let corner = (sps.frame_crop_left_offset, sps.frame_crop_top_offset);
        let shown = sps.visible_rectangle().max;
        if corner != (0, 0) || shown.x < size.0 || shown.y < size.1 {
            return Err(no("a picture of another size"));
        }
        let mut profile = profile(&sps)?;
        // What is made for the simplest is read by all.
        if !display.has(profile, va::DECODE) {
            profile = va::HIGH;
        }
        if !display.takes(profile, va::DECODE, coded) {
            return Err(no("too large for the graphics adapter"));
        }
        let pictures = usize::from(sps.max_num_ref_frames).clamp(1, 16) + 2;
        let context = Context::new(display.clone(), (profile, va::DECODE), &[], coded, pictures)?;
        Ok(Self {
            sps,
            context,
            kept: Vec::new(),
            frame: 0,
            order: (0, 0),
            rounds: 0,
            before: 0,
        })
    }

    fn reference(&self, k: &Kept) -> Reference {
        Reference {
            surface: self.context.surface(k.picture),
            frame: k.frame,
            flags: va::SHORT_TERM,
            top: k.top,
            bottom: k.bottom,
            reserved: [0; va::LOW],
        }
    }

    /// Reads one picture; which of the context's it became.
    fn picture(&mut self, slices: &[Slice<'_>], pps: &Pps) -> Result<usize, Error> {
        let first = slices.first().ok_or_else(|| no("no picture"))?;
        let h = &first.header;
        let key = first.nalu.header.type_ == NaluType::SliceIdr;
        let is_kept = first.nalu.header.ref_idc != 0;
        let round = self.sps.max_frame_num();
        let frame = u32::from(h.frame_num);
        if !key && self.kept.is_empty() {
            return Err(no("it does not begin here"));
        }
        // One that is missing would show for long.
        if !key && frame != self.frame && frame != (self.frame + 1) % round {
            return Err(no("a picture is missing"));
        }
        let order = order(self, h, key, is_kept)?;
        let used = |p: &usize| self.kept.iter().any(|k| k.picture == *p);
        let free = (0..self.context.count()).find(|p| !used(p));
        let picture = free.ok_or_else(|| no("no room"))?;
        let now = Kept {
            picture,
            frame,
            top: order.top,
            bottom: order.bottom,
        };
        let before = if key { Vec::new() } else { self.kept.clone() };
        let known: Vec<Reference> = before.iter().map(|k| self.reference(k)).collect();
        let current = Reference {
            flags: if is_kept { va::SHORT_TERM } else { 0 },
            ..self.reference(&now)
        };
        let about = about_picture((&self.sps, pps), h, current, &known, is_kept);
        let mut all = vec![
            self.context.buffer(kind::PICTURE, &[about])?,
            self.context.buffer(kind::MATRIX, &[matrix(pps)])?,
        ];
        for slice in slices {
            let refers = if slice.header.slice_type.is_p() {
                list(&before, &slice.header, round)?
            } else if slice.header.slice_type.is_i() {
                Vec::new()
            } else {
                return Err(no("a slice that refers both ways"));
            };
            let refers: Vec<Reference> = refers.iter().map(|k| self.reference(k)).collect();
            let about = about_slice(slice, pps, &refers)?;
            all.push(self.context.buffer(kind::SLICE, &[about])?);
            all.push(self.context.buffer(kind::SLICE_DATA, slice.nalu.as_ref())?);
        }
        self.context.run(picture, &all)?;
        drop(all);
        if is_kept {
            keep(&mut self.kept, now, &self.sps, h, key)?;
            self.frame = frame;
            self.order = order.order;
        }
        self.rounds = order.rounds;
        self.before = frame;
        Ok(picture)
    }
}

impl Adapter {
    fn read(&mut self, data: &[u8]) -> Result<Option<Pixels>, Error> {
        let mut slices = Vec::new();
        let mut from = Cursor::new(data);
        while let Ok(nalu) = Nalu::next(&mut from) {
            match nalu.header.type_ {
                NaluType::Sps => {
                    self.parser.parse_sps(&nalu).map_err(no)?;
                }
                NaluType::Pps => {
                    self.parser.parse_pps(&nalu).map_err(no)?;
                }
                NaluType::Slice | NaluType::SliceIdr => {
                    slices.push(self.parser.parse_slice_header(nalu).map_err(no)?);
                }
                NaluType::SliceDpa | NaluType::SliceDpb | NaluType::SliceDpc => {
                    return Err(no("a picture in parts"));
                }
                _ => {}
            }
        }
        let Some(first) = slices.first() else {
            return Ok(None);
        };
        // One picture comes at a time.
        if slices[1..].iter().any(|s| s.header.first_mb_in_slice == 0) {
            return Err(no("two pictures at once"));
        }
        let id = first.header.pic_parameter_set_id;
        let pps = self.parser.get_pps(id).map(Rc::clone);
        let pps = pps.ok_or_else(|| no("nothing says how it is made"))?;
        let mut stream = match self.stream.take() {
            Some(stream) if is_same(&stream.sps, &pps.sps) => stream,
            _ => Stream::new(&self.display, pps.sps.clone(), self.size)?,
        };
        stream.sps = pps.sps.clone();
        let picture = stream.picture(&slices, &pps)?;
        let (width, height) = self.size;
        let bitmap = stream.context.read(picture, |p| {
            color::from_nv12([p.light, p.color], p.rows, width, height)
        })?;
        self.stream = Some(stream);
        Ok(Some(Pixels::Memory(Arc::new(bitmap))))
    }
}

impl Decoder for Adapter {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn hardware(&self) -> bool {
        true
    }

    fn decode(&mut self, data: &[u8]) -> Result<Option<Pixels>, Error> {
        self.read(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_go_from_the_corner_on() {
        let small = from_zigzag(&std::array::from_fn::<u8, 16, _>(|i| i as u8), 4);
        assert_eq!(
            small,
            [0, 1, 5, 6, 2, 4, 7, 12, 3, 8, 11, 13, 9, 10, 14, 15]
        );
        let large = from_zigzag(&std::array::from_fn::<u8, 64, _>(|i| i as u8), 8);
        assert_eq!(large[..8], [0, 1, 5, 6, 14, 15, 27, 28]);
        assert_eq!(large[56..], [35, 36, 48, 49, 57, 58, 62, 63]);
    }

    fn kept(frames: &[u32]) -> Vec<Kept> {
        let one = |(picture, frame): (usize, &u32)| Kept {
            picture,
            frame: *frame,
            top: 0,
            bottom: 0,
        };
        frames.iter().enumerate().map(one).collect()
    }

    fn frames(kept: &[Kept]) -> Vec<u32> {
        kept.iter().map(|k| k.frame).collect()
    }

    #[test]
    fn the_nearest_is_first_also_after_the_numbers_begin_again() {
        let mut h = SliceHeader {
            frame_num: 1,
            num_ref_idx_l0_active_minus1: 2,
            ..SliceHeader::default()
        };
        let all = kept(&[14, 0, 15]);
        assert_eq!(frames(&list(&all, &h, 16).unwrap_or_default()), [0, 15, 14]);
        // Unless it says otherwise: three before this one is first.
        h.ref_pic_list_modification_flag_l0 = true;
        h.ref_pic_list_modification_l0 = vec![RefPicListModification {
            abs_diff_pic_num_minus1: 2,
            ..RefPicListModification::default()
        }];
        assert_eq!(frames(&list(&all, &h, 16).unwrap_or_default()), [14, 0, 15]);
        h.ref_pic_list_modification_l0[0].abs_diff_pic_num_minus1 = 6;
        assert!(list(&all, &h, 16).is_err());
    }

    #[test]
    fn the_oldest_goes_when_there_is_no_room() {
        let sps = Sps {
            max_num_ref_frames: 2,
            ..Sps::default()
        };
        let h = SliceHeader {
            frame_num: 0,
            ..SliceHeader::default()
        };
        let mut all = kept(&[15, 14]);
        let now = Kept {
            picture: 2,
            ..kept(&[0])[0]
        };
        assert!(keep(&mut all, now, &sps, &h, false).is_ok());
        assert_eq!(frames(&all), [15, 0]);
        assert!(keep(&mut all, now, &sps, &h, true).is_ok());
        assert_eq!(frames(&all), [0]);
    }
}
