// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! How PipeWire writes down what is wanted and what is so: values with their
//! size and kind before them, in fours of two words. Only what a picture's
//! format takes.

const INT: u32 = 4;
const ID: u32 = 3;
const RECTANGLE: u32 = 10;
const FRACTION: u32 = 11;
const OBJECT: u32 = 15;
const CHOICE: u32 = 19;
/// Kinds of choices: the first value is the one that is liked best.
const RANGE: u32 = 1;
const ENUM: u32 = 3;
const FLAGS: u32 = 4;

const FORMAT: u32 = 0x4_0003;
const BUFFERS: u32 = 0x4_0004;
const META: u32 = 0x4_0005;

/// Numbers of what is asked for and told.
pub const PARAM_ENUM_FORMAT: u32 = 3;
pub const PARAM_FORMAT: u32 = 4;
const PARAM_BUFFERS: u32 = 5;
const PARAM_META: u32 = 6;

const MEDIA_TYPE: u32 = 1;
const MEDIA_SUBTYPE: u32 = 2;
const VIDEO_FORMAT: u32 = 0x2_0001;
const VIDEO_SIZE: u32 = 0x2_0003;
const VIDEO_RATE: u32 = 0x2_0004;
const VIDEO_MOST: u32 = 0x2_0005;
const VIDEO: u32 = 2;
const RAW: u32 = 1;

/// How four bytes of a pixel are ordered; the fourth means nothing here.
pub const RGBX: u32 = 7;
pub const BGRX: u32 = 8;
pub const RGBA: u32 = 11;
pub const BGRA: u32 = 12;

/// Beside a picture: when it is from, and the cursor.
pub const META_HEADER: u32 = 1;
pub const META_CURSOR: u32 = 5;
const HEADER_BYTES: u32 = 32;
/// The cursor, and a picture of it this wide and high at most.
const LARGEST_CURSOR: u32 = 384;
const CURSOR_BYTES: u32 = 28 + 20;

/// Ordinary memory, by an address or a file.
const IN_MEMORY: u32 = 1 << 1 | 1 << 2;

struct Value {
    kind: u32,
    body: Vec<u32>,
}

fn plain(kind: u32, body: &[u32]) -> Value {
    Value {
        kind,
        body: body.to_vec(),
    }
}

/// Values of one kind, of `size` words each.
fn choice(how: u32, kind: u32, size: u32, values: &[u32]) -> Value {
    let mut body = vec![how, 0, size * 4, kind];
    body.extend(values);
    Value { kind: CHOICE, body }
}

/// An object as it is handed over, whose address has to be one of eight bytes'.
fn object(kind: u32, id: u32, properties: Vec<(u32, Value)>) -> Vec<u64> {
    let mut words = vec![0, OBJECT, kind, id];
    for (name, value) in properties {
        let size = u32::try_from(value.body.len() * 4).unwrap_or(0);
        words.extend([name, 0, size, value.kind]);
        words.extend(value.body);
        if words.len() % 2 == 1 {
            words.push(0);
        }
    }
    words[0] = u32::try_from((words.len() - 2) * 4).unwrap_or(0);
    let pairs = words.as_chunks::<2>().0.iter();
    let join = |[a, b]: &[u32; 2]| {
        let ([a, b, c, d], [e, f, g, h]) = (a.to_ne_bytes(), b.to_ne_bytes());
        u64::from_ne_bytes([a, b, c, d, e, f, g, h])
    };
    pairs.map(join).collect()
}

/// The pictures that are understood, in any size, whenever something changes.
pub fn formats() -> Vec<u64> {
    let rate = |v: [u32; 2]| plain(FRACTION, &v);
    object(
        FORMAT,
        PARAM_ENUM_FORMAT,
        vec![
            (MEDIA_TYPE, plain(ID, &[VIDEO])),
            (MEDIA_SUBTYPE, plain(ID, &[RAW])),
            (
                VIDEO_FORMAT,
                choice(ENUM, ID, 1, &[BGRX, BGRX, BGRA, RGBX, RGBA]),
            ),
            (
                VIDEO_SIZE,
                choice(RANGE, RECTANGLE, 2, &[1920, 1080, 1, 1, 16384, 16384]),
            ),
            (VIDEO_RATE, rate([0, 1])),
            (
                VIDEO_MOST,
                choice(RANGE, FRACTION, 2, &[60, 1, 1, 1, 240, 1]),
            ),
        ],
    )
}

/// The memory that pictures of a format come in.
pub fn buffers() -> Vec<u64> {
    object(
        BUFFERS,
        PARAM_BUFFERS,
        vec![
            (1, choice(RANGE, INT, 1, &[4, 2, 8])),
            (2, plain(INT, &[1])),
            (6, choice(FLAGS, INT, 1, &[IN_MEMORY])),
        ],
    )
}

pub fn header() -> Vec<u64> {
    let size = plain(INT, &[HEADER_BYTES]);
    object(
        META,
        PARAM_META,
        vec![(1, plain(ID, &[META_HEADER])), (2, size)],
    )
}

pub fn cursor() -> Vec<u64> {
    let bytes = |side: u32| CURSOR_BYTES + side * side * 4;
    let sizes = [bytes(64), bytes(1), bytes(LARGEST_CURSOR)];
    let size = choice(RANGE, INT, 1, &sizes);
    object(
        META,
        PARAM_META,
        vec![(1, plain(ID, &[META_CURSOR])), (2, size)],
    )
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    let four = bytes.get(at * 4..at * 4 + 4)?;
    Some(u32::from_ne_bytes(four.try_into().ok()?))
}

/// How the pixels of a format are ordered, its width and its height; from the
/// whole object, with its size before it.
pub fn format(bytes: &[u8]) -> Option<(u32, u32, u32)> {
    let word = |at| word(bytes, at);
    let end = word(0)? as usize / 4 + 2;
    if word(1)? != OBJECT || word(2)? != FORMAT {
        return None;
    }
    let (mut order, mut size) = (None, None);
    let mut at = 4;
    while at + 4 <= end {
        let (name, length, kind) = (word(at)?, word(at + 2)?, word(at + 3)?);
        // Of a choice that is none any more, the one there is.
        let value = if kind == CHOICE { at + 8 } else { at + 4 };
        match name {
            VIDEO_FORMAT => order = Some(word(value)?),
            VIDEO_SIZE => size = Some((word(value)?, word(value + 1)?)),
            _ => {}
        }
        at += 4 + (length as usize).div_ceil(8) * 2;
    }
    let (width, height) = size?;
    Some((order?, width, height))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn bytes(words: &[u64]) -> Vec<u8> {
        words.iter().flat_map(|w| w.to_ne_bytes()).collect()
    }

    #[test]
    fn a_format_is_read_as_it_is_written() {
        let wanted = bytes(&formats());
        // The size is that of what follows.
        let size = u32::from_ne_bytes(wanted[..4].try_into().unwrap());
        assert_eq!(size as usize, wanted.len() - 8);
        assert_eq!(format(&wanted), Some((BGRX, 1920, 1080)));
        let is = object(
            FORMAT,
            PARAM_FORMAT,
            vec![
                (MEDIA_TYPE, plain(ID, &[VIDEO])),
                (VIDEO_FORMAT, plain(ID, &[RGBA])),
                (VIDEO_SIZE, plain(RECTANGLE, &[1280, 800])),
            ],
        );
        assert_eq!(format(&bytes(&is)), Some((RGBA, 1280, 800)));
    }

    #[test]
    fn what_is_cut_short_is_none() {
        let wanted = bytes(&formats());
        for length in [0, 3, 8, 20, 60] {
            assert_eq!(format(&wanted[..length]), None, "{length}");
        }
        assert_eq!(format(&bytes(&buffers())), None);
    }
}
