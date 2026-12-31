// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! H.264 made by a graphics adapter.

use std::{ffi::c_int, io::Cursor};

use capture::{Device, Picture};
use cros_codecs::codec::h264::parser::{Nalu, NaluType, Parser};

use super::{
    headers::{About, Header, NUMBER_BITS, QUANTIZER},
    va::{self, Buffer, Context, Display, Reference, kind},
};
use crate::{Codec, Encoder, Error, Packet, Settings, color};

/// `VA_RC_*`.
const CONSTANT: u32 = 2;
const VARIABLE: u32 = 4;
/// `VA_ENC_PACKED_HEADER_*`.
const SEQUENCE: u32 = 1;
const PICTURE: u32 = 2;
const SLICE: u32 = 4;
/// Drivers want to know when the next picture that stands alone comes. It
/// comes when it is asked for.
const FAR: u32 = 3600;
/// How long the rate may be another: what is on its way has to be shown soon.
const WINDOW_MS: u32 = 500;

/// Where an adapter encodes H.264, if it does.
fn way(display: &Display) -> Option<(c_int, c_int)> {
    let profiles = [va::HIGH, va::MAIN, va::BASELINE];
    let entries = [va::ENCODE, va::ENCODE_LOW_POWER];
    let all = profiles.iter().flat_map(|p| entries.map(|e| (*p, e)));
    all.into_iter().find(|(p, e)| display.has(*p, *e))
}

fn found() -> impl Iterator<Item = (String, Display, (c_int, c_int))> {
    va::nodes().into_iter().filter_map(|node| {
        let display = Display::open(&node).ok()?;
        let way = way(&display)?;
        let place = node.file_name()?.to_string_lossy().into_owned();
        Some((format!("{} ({place})", display.vendor()), display, way))
    })
}

pub fn encoders() -> Vec<(String, bool)> {
    found().map(|(name, ..)| (name, true)).collect()
}

pub fn encoder(
    settings: Settings,
    device: Option<&Device>,
    software: bool,
    failed: &[String],
) -> Result<Box<dyn Encoder>, Error> {
    // Pictures are in memory here.
    let _ = device;
    let mut why = Error("this system has no encoder of H.264".into());
    if software {
        return Err(why);
    }
    for (name, display, way) in found().filter(|f| !failed.contains(&f.0)) {
        match Adapter::new(name, display, way, settings) {
            Ok(encoder) => return Ok(Box::new(encoder)),
            Err(e) => why = e,
        }
    }
    Err(why)
}

struct Adapter {
    name: String,
    context: Context,
    about: About,
    settings: Settings,
    /// `VA_ENC_PACKED_HEADER_*` that the driver takes from us.
    packs: u32,
    /// The rate is to be told with the next picture.
    fresh: bool,
    /// How many pictures there were since the last one that stands alone;
    /// `None` before the first.
    since: Option<u32>,
    /// How many of those there were.
    keys: u16,
    /// The parameters as the driver wrote them last.
    said: [Option<Vec<u8>>; 2],
    /// Reads what the driver writes.
    parser: Parser,
    nv12: Vec<u8>,
}

/// What is encoded, and two that take turns in being what the next picture
/// refers to.
const NEW: usize = 0;
const PICTURES: usize = 3;

impl Adapter {
    fn new(
        name: String,
        display: Display,
        (profile, entry): (c_int, c_int),
        settings: Settings,
    ) -> Result<Self, Error> {
        let even = (color::even(settings.width), color::even(settings.height));
        let about = About::new(profile, even, settings.frames_per_second);
        let size = (about.blocks.0 * 16, about.blocks.1 * 16);
        if !display.takes(profile, entry, size) {
            return Err(Error(format!("{name} has no pictures of this size")));
        }
        let ask = |kind| display.attribute(profile, entry, kind).unwrap_or(0);
        let rates = ask(va::RATE_CONTROL);
        let rate = [CONSTANT, VARIABLE].into_iter().find(|r| rates & r != 0);
        let rate = rate.ok_or_else(|| Error(format!("{name} keeps to no rate")))?;
        let packs = ask(va::PACKED_HEADERS) & (SEQUENCE | PICTURE | SLICE);
        let mut with = vec![(va::RATE_CONTROL, rate)];
        if packs != 0 {
            with.push((va::PACKED_HEADERS, packs));
        }
        let context = Context::new(display, (profile, entry), &with, size, PICTURES)?;
        Ok(Self {
            name,
            context,
            about,
            settings,
            packs,
            fresh: true,
            since: None,
            keys: 0,
            said: [None, None],
            parser: Parser::default(),
            nv12: vec![0; color::nv12_size(even.0 as usize, even.1)],
        })
    }

    fn pack<'a>(
        &'a self,
        which: u32,
        header: &Header,
        to: &mut Vec<Buffer<'a>>,
    ) -> Result<(), Error> {
        if self.packs & which == 0 {
            return Ok(());
        }
        let about = va::Packed {
            // They are counted here, and are bits there.
            kind: which.ilog2() + 1,
            bits: header.bits,
            escaped: 1,
            reserved: [0; va::LOW],
        };
        to.push(self.context.buffer(kind::PACKED_ABOUT, &[about])?);
        to.push(self.context.buffer(kind::PACKED, &header.bytes)?);
        Ok(())
    }

    fn sequence(&self) -> va::EncSequence {
        let bits = NUMBER_BITS - 4;
        let about = &self.about;
        va::EncSequence {
            id: 0,
            level: about.level,
            intra_period: FAR,
            idr_period: FAR,
            ip_period: 1,
            bits_per_second: self.settings.bits_per_second,
            references: 1,
            width_in_blocks: u16::try_from(about.blocks.0).unwrap_or(0),
            height_in_blocks: u16::try_from(about.blocks.1).unwrap_or(0),
            // 4:2:0, whole frames, direct_8x8_inference.
            fields: 1 | 1 << 2 | 1 << 5 | bits << 6 | bits << 12,
            depth_light: 0,
            depth_color: 0,
            cycle: 0,
            offset_other: 0,
            offset_bottom: 0,
            offsets: [0; 256],
            crops: (about.crop != (0, 0)).into(),
            crop: [0, about.crop.0 / 2, 0, about.crop.1 / 2],
            has_vui: 1,
            // The same limits as in `About::sequence`.
            vui: 1 << 2 | 15 << 3 | 15 << 8 | 1 << 15,
            aspect: 0,
            aspect_size: [0; 2],
            tick: 1,
            time_scale: self.settings.frames_per_second * 2,
            reserved: [0; va::LOW],
        }
    }

    fn rate<'a>(&'a self, to: &mut Vec<Buffer<'a>>) -> Result<(), Error> {
        let bits = self.settings.bits_per_second;
        let window = bits / 1000 * WINDOW_MS;
        let control = va::RateControl {
            bits_per_second: bits,
            percentage: 100,
            window_ms: WINDOW_MS,
            // Nothing is added where there is little to say.
            flags: 1 << 2,
            ..va::RateControl::default()
        };
        let frames = va::FrameRate {
            frames: self.settings.frames_per_second,
            flags: 0,
            reserved: [0; va::LOW],
        };
        let reservoir = va::Reservoir {
            fullness: window / 4 * 3,
            size: window,
            reserved: [0; va::LOW],
        };
        let misc = kind::ENC_MISC;
        let one = va::Misc {
            kind: 1,
            data: control,
        };
        to.push(self.context.buffer(misc, &[one])?);
        let one = va::Misc {
            kind: 0,
            data: frames,
        };
        to.push(self.context.buffer(misc, &[one])?);
        let one = va::Misc {
            kind: 5,
            data: reservoir,
        };
        to.push(self.context.buffer(misc, &[one])?);
        Ok(())
    }

    /// One of our pictures as others refer to it, by how many there were
    /// before it.
    fn reference(&self, number: u32) -> Reference {
        let order = i32::try_from(number % (1 << 30) * 2).unwrap_or(0);
        Reference {
            surface: self.context.surface(1 + number as usize % 2),
            frame: number % (1 << NUMBER_BITS),
            flags: va::SHORT_TERM,
            top: order,
            bottom: order,
            reserved: [0; va::LOW],
        }
    }

    /// Looks at what the driver made of a picture and has it say all that is to
    /// be known, as some write their parameters once and never again, and not
    /// that no picture waits for another. `None` if it is not this picture:
    /// some drop one when the rate changes, and give an older one for it or
    /// nothing.
    fn check(&mut self, data: Vec<u8>, number: u32) -> Result<Option<Vec<u8>>, Error> {
        let not = |e: String| Error(format!("{} writes no H.264 that is known: {e}", self.name));
        let mut from = Cursor::new(&data[..]);
        loop {
            let begins = usize::try_from(from.position()).unwrap_or(0);
            let Ok(nalu) = Nalu::next(&mut from) else {
                return Ok(None);
            };
            match nalu.header.type_ {
                NaluType::Sps => {
                    let sps = self.parser.parse_sps(&nalu).map_err(not)?;
                    self.said[0] = Some(match About::sequence_like(sps) {
                        Some(ours) => ours.bytes,
                        None => nalu.data.to_vec(),
                    });
                }
                NaluType::Pps => {
                    self.parser.parse_pps(&nalu).map_err(not)?;
                    self.said[1] = Some(nalu.data.to_vec());
                }
                NaluType::Slice | NaluType::SliceIdr => {
                    let is_key = nalu.header.type_ == NaluType::SliceIdr;
                    let slice = self.parser.parse_slice_header(nalu).map_err(not)?;
                    let h = &slice.header;
                    let pps = self.parser.get_pps(h.pic_parameter_set_id);
                    let round = pps.map_or(1, |p| p.sps.max_frame_num());
                    if is_key != (number == 0) || u32::from(h.frame_num) != number % round {
                        return Ok(None);
                    }
                    if !is_key {
                        break;
                    }
                    let mut whole: Vec<u8> =
                        self.said.iter().flatten().flatten().copied().collect();
                    whole.extend_from_slice(&data[begins..]);
                    return Ok(Some(whole));
                }
                _ => {}
            }
        }
        Ok(Some(data))
    }

    fn run(&self, number: u32) -> Result<Vec<u8>, Error> {
        let key = number == 0;
        let now = Reference {
            flags: 0,
            ..self.reference(number)
        };
        let before = number.checked_sub(1).map(|n| self.reference(n));
        let wrap = |n: u32| u16::try_from(n % (1 << NUMBER_BITS)).unwrap_or(0);
        let (frame, order) = (wrap(number), wrap(number * 2));
        let idr = self.keys % 2;
        let blocks = self.about.blocks.0 * self.about.blocks.1;
        // More than pixels need as they are.
        let coded = self.context.room(blocks as usize * 400 + 4096)?;
        let mut all = Vec::new();
        if key {
            all.push(
                self.context
                    .buffer(kind::ENC_SEQUENCE, &[self.sequence()])?,
            );
        }
        if key || self.fresh {
            self.rate(&mut all)?;
        }
        if key {
            self.pack(SEQUENCE, &self.about.sequence(), &mut all)?;
            self.pack(PICTURE, &self.about.picture(), &mut all)?;
        }
        let mut references = [Reference::NO; 16];
        let mut lists = [[Reference::NO; 32]; 2];
        if let Some(before) = before {
            references[0] = before;
            lists[0][0] = before;
        }
        let flag = |on: bool, at: u32| u32::from(on) << at;
        let picture = va::EncPicture {
            now,
            references,
            coded: coded.id,
            id: 0,
            sequence: 0,
            last: 0,
            frame,
            quantizer: QUANTIZER,
            references_less_one: [0; 2],
            color_offsets: [0; 2],
            // It is a reference, and says how its blocks' edges are smoothed.
            fields: flag(key, 0)
                | 1 << 1
                | flag(self.about.cabac(), 3)
                | flag(self.about.is_high(), 8)
                | 1 << 9,
            reserved: [0; va::LOW],
        };
        all.push(self.context.buffer(kind::ENC_PICTURE, &[picture])?);
        self.pack(SLICE, &self.about.slice(key, frame, order, idr), &mut all)?;
        let slice = va::EncSlice {
            first: 0,
            blocks,
            about_blocks: va::NONE,
            kind: if key { 2 } else { 0 },
            picture: 0,
            idr,
            order,
            order_bottom: 0,
            order_more: [0; 2],
            direct_spatial: 0,
            overrides: 0,
            references_less_one: [0; 2],
            lists,
            denominators: [0; 2],
            weights: [va::Weights::NO; 2],
            cabac: 0,
            quantizer: 0,
            no_deblocking: 0,
            alpha: 0,
            beta: 0,
            reserved: [0; va::LOW],
        };
        all.push(self.context.buffer(kind::ENC_SLICE, &[slice])?);
        self.context.run(NEW, &all)?;
        coded.coded()
    }
}

impl Encoder for Adapter {
    fn codec(&self) -> Codec {
        Codec::H264
    }

    fn name(&self) -> String {
        self.name.clone()
    }

    fn hardware(&self) -> bool {
        true
    }

    fn set_rate(&mut self, bits_per_second: u32, frames_per_second: u32) {
        self.settings.bits_per_second = bits_per_second;
        self.settings.frames_per_second = frames_per_second.max(1);
        self.fresh = true;
    }

    fn encode(&mut self, picture: &Picture, key: bool) -> Result<Packet, Error> {
        let bitmap = picture.pixels.to_memory();
        let bitmap = bitmap.map_err(|e| Error(e.to_string()))?;
        if (bitmap.width, bitmap.height) != (self.settings.width, self.settings.height) {
            return Err(Error("a picture of another size".into()));
        }
        color::to_nv12(&bitmap, &mut self.nv12);
        let row = color::even(bitmap.width) as usize;
        let mut number = match self.since {
            Some(since) if !key => since + 1,
            _ => 0,
        };
        self.context.write(NEW, &self.nv12, row)?;
        let data = loop {
            let made = self.run(number)?;
            if number == 0 {
                self.keys = self.keys.wrapping_add(1);
            }
            match self.check(made, number)? {
                Some(data) => break data,
                // Once more, from a new beginning.
                None if number != 0 => number = 0,
                None => return Err(Error(format!("{} loses pictures", self.name))),
            }
        };
        let key = number == 0;
        self.since = Some(number);
        self.fresh = false;
        Ok(Packet { data, key })
    }
}
