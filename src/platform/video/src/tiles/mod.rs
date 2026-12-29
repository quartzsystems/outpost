// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Outpost's own codec, for systems that have none: the picture is cut into
//! tiles, and only those that changed are sent.
//!
//! Screens are mostly text and flat areas: a tile with few colors is sent as
//! a list of them and which pixel has which, so that text stays sharp. The
//! others are sent as waves, like photographs are ([`soft`]). When the line has
//! no room for that, colors and waves become coarser; and when it has room
//! again and nothing moves, the coarse tiles are sent once more.
//!
//! A picture is: 1 if it stands alone, or 0; how many parts it has; and each
//! part's length and its tiles, compressed.

mod soft;

use std::{sync::Arc, thread, time::Instant};

use capture::{Bitmap, Picture, Pixels};
use miniz_oxide::{deflate::compress_to_vec, inflate::decompress_to_vec_with_limit};

use crate::{Codec, Decoder, Encoder, Error, Packet, Settings};

pub const NAME: &str = "Outpost Tiles";

/// Of a tile. Those at the edges may be smaller.
const SIDE: usize = 64;
/// How hard it tries to make tiles smaller: more takes longer than sending.
const EFFORT: u8 = 2;
/// Tiles that are worth a thread of their own.
const TILES: usize = 40;
/// Of what may be sent, as much can be saved up while nothing changes, in
/// seconds.
pub const SAVED: f32 = 0.4;

/// What a tile is sent as: one color, a list of them, or waves of a level.
const ONE: u8 = 0;
const LIST: u8 = 1;
const WAVES: u8 = 2;

/// How well a tile is kept.
struct Level {
    /// Bits of each color that are left out.
    without: u32,
    /// More colors than this are not sent as a list.
    colors: usize,
    step: f32,
    /// Each pixel has a color of its own, not each four.
    whole: bool,
}

const LEVELS: [Level; 6] = [
    level(0, 256, 1.5, true),
    level(0, 256, 5.0, true),
    level(2, 128, 11.0, false),
    level(3, 64, 20.0, false),
    level(4, 64, 36.0, false),
    level(5, 32, 64.0, false),
];

const fn level(without: u32, colors: usize, step: f32, whole: bool) -> Level {
    Level {
        without,
        colors,
        step,
        whole,
    }
}

/// Pixels as blue, green and red in the lowest three bytes.
struct Tile {
    width: usize,
    height: usize,
    colors: [u32; SIDE * SIDE],
}

impl Tile {
    fn new() -> Self {
        Self {
            width: 0,
            height: 0,
            colors: [0; SIDE * SIDE],
        }
    }

    fn pixels(&self) -> &[u32] {
        &self.colors[..self.width * self.height]
    }
}

/// How a picture is cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Grid {
    width: usize,
    height: usize,
}

impl Grid {
    fn new(width: u32, height: u32) -> Result<Self, Error> {
        let grid = Self {
            width: width as usize,
            height: height as usize,
        };
        if width == 0 || height == 0 || grid.tiles() > usize::from(u16::MAX) {
            return Err(Error("a picture of an impossible size".into()));
        }
        Ok(grid)
    }

    fn across(&self) -> usize {
        self.width.div_ceil(SIDE)
    }

    fn tiles(&self) -> usize {
        self.across() * self.height.div_ceil(SIDE)
    }

    /// Where a tile begins, and its size.
    fn place(&self, tile: usize) -> (usize, usize, usize, usize) {
        let (x, y) = (tile % self.across() * SIDE, tile / self.across() * SIDE);
        (x, y, SIDE.min(self.width - x), SIDE.min(self.height - y))
    }

    /// The bytes of each of a tile's rows in the picture.
    fn rows(&self, tile: usize) -> impl Iterator<Item = std::ops::Range<usize>> + use<> {
        let (x, y, w, h) = self.place(tile);
        let row = self.width * 4;
        (y..y + h).map(move |y| y * row + x * 4..y * row + (x + w) * 4)
    }

    fn cut(&self, tile: usize, from: &Bitmap, to: &mut Tile) {
        (.., to.width, to.height) = self.place(tile);
        let mut colors = to.colors.iter_mut();
        for row in self.rows(tile) {
            for (pixel, color) in from.data[row].as_chunks::<4>().0.iter().zip(&mut colors) {
                *color = u32::from_le_bytes(*pixel) & 0x00ff_ffff;
            }
        }
    }

    fn put(&self, tile: usize, from: &Tile, to: &mut Bitmap) {
        let mut colors = from.colors.iter();
        for row in self.rows(tile) {
            let pixels = to.data[row].as_chunks_mut::<4>().0;
            for (pixel, color) in pixels.iter_mut().zip(&mut colors) {
                *pixel = (color | 0xff00_0000).to_le_bytes();
            }
        }
    }
}

/// Reads with care: what comes from another machine may be anything.
struct Read<'a>(&'a [u8]);

impl<'a> Read<'a> {
    fn byte(&mut self) -> Option<u8> {
        let (first, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(*first)
    }

    fn bytes(&mut self, count: usize) -> Option<&'a [u8]> {
        let (bytes, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(bytes)
    }

    fn color(&mut self) -> Option<u32> {
        let bytes = self.bytes(3)?;
        Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], 0]))
    }
}

/// A list's colors, found by a table: each is looked for once for every pixel.
struct List {
    colors: Vec<u32>,
    /// One more than the place in the list, or 0.
    table: [u16; 1024],
}

impl List {
    /// Which color of the list each pixel has; `None` if they are too many.
    fn of(tile: &mut Tile, most: usize, places: &mut [u8]) -> Option<Self> {
        let mut list = Self {
            colors: Vec::with_capacity(most),
            table: [0; 1024],
        };
        let (mut last, mut last_place) = (None, 0);
        for (color, place) in tile.pixels().iter().zip(places) {
            if last != Some(*color) {
                last_place = list.place(*color, most)?;
                last = Some(*color);
            }
            *place = last_place;
        }
        Some(list)
    }

    fn place(&mut self, color: u32, most: usize) -> Option<u8> {
        let mut at = (color.wrapping_mul(0x9e37_79b1) >> 22) as usize;
        loop {
            match self.table[at] {
                0 if self.colors.len() == most => return None,
                0 => {
                    self.colors.push(color);
                    self.table[at] = u16::try_from(self.colors.len()).ok()?;
                    return u8::try_from(self.colors.len() - 1).ok();
                }
                found if self.colors[usize::from(found) - 1] == color => {
                    return u8::try_from(found - 1).ok();
                }
                _ => at = (at + 1) % self.table.len(),
            }
        }
    }
}

/// How many pixels share a byte, with so many colors.
fn in_a_byte(colors: usize) -> usize {
    match colors {
        0..=2 => 8,
        3..=4 => 4,
        5..=16 => 2,
        _ => 1,
    }
}

/// Writes a tile; whether it is exactly as it was.
fn write(tile: &mut Tile, level: usize, out: &mut Vec<u8>) -> bool {
    let Level {
        without,
        colors: most,
        step,
        whole,
    } = LEVELS[level];
    let mut places = [0; SIDE * SIDE];
    let list = if without == 0 {
        List::of(tile, most, &mut places)
    } else {
        // To the middle of what is no longer told apart.
        let keep = (0xff << without & 0xff) * 0x0001_0101;
        let middle = (1 << (without - 1)) * 0x0001_0101;
        let mut fewer = Tile::new();
        (fewer.width, fewer.height) = (tile.width, tile.height);
        for (to, from) in fewer.colors.iter_mut().zip(tile.pixels()) {
            // Black and white stay what they are.
            *to = match *from {
                0 | 0x00ff_ffff => *from,
                color => color & keep | middle,
            };
        }
        List::of(&mut fewer, most, &mut places)
    };
    let Some(list) = list else {
        out.push(WAVES + u8::try_from(level).unwrap_or(0));
        soft::write(tile, step, whole, out);
        return false;
    };
    if let [color] = list.colors[..] {
        out.push(ONE);
        out.extend(&color.to_le_bytes()[..3]);
    } else {
        out.push(LIST);
        out.push(u8::try_from(list.colors.len() - 1).unwrap_or(0));
        for color in &list.colors {
            out.extend(&color.to_le_bytes()[..3]);
        }
        let shared = in_a_byte(list.colors.len());
        for row in places[..tile.pixels().len()].chunks(tile.width) {
            out.extend(row.chunks(shared).map(|pixels| {
                let all = pixels.iter().rev();
                all.fold(0u8, |byte, p| byte << (8 / shared % 8) | p)
            }));
        }
    }
    without == 0
}

/// Reads a tile whose size is set.
fn read(tile: &mut Tile, from: &mut Read<'_>) -> Option<()> {
    let count = tile.width * tile.height;
    match from.byte()? {
        ONE => {
            let color = from.color()?;
            tile.colors[..count].fill(color);
        }
        LIST => {
            let mut colors = [0; 256];
            let many = usize::from(from.byte()?) + 1;
            for color in &mut colors[..many] {
                *color = from.color()?;
            }
            let shared = in_a_byte(many);
            let bits = 8 / shared;
            let (width, height) = (tile.width, tile.height);
            for y in 0..height {
                let row = from.bytes(width.div_ceil(shared))?;
                for x in 0..width {
                    let place = row[x / shared] >> (x % shared * bits);
                    let place = usize::from(place) & ((1 << bits) - 1);
                    tile.colors[y * width + x] = colors[place];
                }
            }
        }
        kind => {
            let level = LEVELS.get(usize::from(kind.checked_sub(WAVES)?))?;
            soft::read(tile, level.step, level.whole, from)?;
        }
    }
    Some(())
}

/// Compresses these tiles: each part's bytes, and which tiles are not exactly
/// as they were.
fn compress(
    grid: Grid,
    bitmap: &Bitmap,
    tiles: &[usize],
    level: usize,
) -> (Vec<Vec<u8>>, Vec<usize>) {
    let most = thread::available_parallelism()
        .map_or(1, usize::from)
        .min(4);
    let threads = (tiles.len() / TILES).clamp(1, most);
    let part = |tiles: &[usize]| {
        let (mut out, mut coarse) = (Vec::new(), Vec::new());
        let mut tile = Tile::new();
        for &number in tiles {
            grid.cut(number, bitmap, &mut tile);
            out.extend(u16::try_from(number).unwrap_or(0).to_le_bytes());
            if !write(&mut tile, level, &mut out) {
                coarse.push(number);
            }
        }
        (compress_to_vec(&out, EFFORT), coarse)
    };
    let done: Vec<_> = thread::scope(|scope| {
        let parts = tiles.chunks(tiles.len().div_ceil(threads).max(1));
        let running: Vec<_> = parts.map(|p| scope.spawn(|| part(p))).collect();
        running.into_iter().filter_map(|t| t.join().ok()).collect()
    });
    let (parts, coarse): (Vec<_>, Vec<_>) = done.into_iter().unzip();
    (parts, coarse.concat())
}

pub struct TileEncoder {
    grid: Grid,
    settings: Settings,
    before: Option<Arc<Bitmap>>,
    /// How well each tile was last sent; 0 is as well as can be.
    sent: Vec<u8>,
    level: usize,
    /// How many bytes may be sent at once, and since when.
    room: f32,
    at: Instant,
}

impl TileEncoder {
    pub fn new(settings: Settings) -> Result<Self, Error> {
        let grid = Grid::new(settings.width, settings.height)?;
        Ok(Self {
            grid,
            settings,
            before: None,
            sent: vec![0; grid.tiles()],
            level: 0,
            room: f32::MAX,
            at: Instant::now(),
        })
    }

    #[allow(clippy::cast_precision_loss)]
    fn bytes_per_second(&self) -> f32 {
        self.settings.bits_per_second as f32 / 8.0
    }

    /// How many bytes this picture may have.
    #[allow(clippy::cast_precision_loss)]
    fn allowed(&mut self) -> f32 {
        let now = Instant::now();
        let gained = now.duration_since(self.at).as_secs_f32() * self.bytes_per_second();
        self.at = now;
        self.room = (self.room + gained).min(self.bytes_per_second() * SAVED);
        // Even when there is no room: what one picture is due.
        self.room
            .max(self.bytes_per_second() / self.settings.frames_per_second.max(1) as f32)
    }

    fn changed(&self, bitmap: &Bitmap, key: bool) -> Vec<usize> {
        let all = 0..self.grid.tiles();
        match &self.before {
            Some(before) if !key => all
                .filter(|t| {
                    let mut rows = self.grid.rows(*t);
                    rows.any(|row| before.data[row.clone()] != bitmap.data[row])
                })
                .collect(),
            _ => all.collect(),
        }
    }

    fn note(&mut self, tiles: &[usize], coarse: &[usize], level: usize) {
        for tile in tiles {
            self.sent[*tile] = 0;
        }
        for tile in coarse {
            self.sent[*tile] = u8::try_from(level).unwrap_or(u8::MAX);
        }
    }
}

#[allow(clippy::cast_precision_loss)]
fn size(parts: &[Vec<u8>]) -> f32 {
    parts.iter().map(Vec::len).sum::<usize>() as f32
}

impl Encoder for TileEncoder {
    fn codec(&self) -> Codec {
        Codec::Tiles
    }

    fn name(&self) -> String {
        NAME.into()
    }

    fn hardware(&self) -> bool {
        false
    }

    fn set_rate(&mut self, bits_per_second: u32, frames_per_second: u32) {
        self.settings.bits_per_second = bits_per_second;
        self.settings.frames_per_second = frames_per_second;
    }

    fn encode(&mut self, picture: &Picture, key: bool) -> Result<Packet, Error> {
        let to_memory = picture.pixels.to_memory();
        let bitmap = to_memory.map_err(|e| Error(e.to_string()))?;
        if (bitmap.width, bitmap.height) != (self.settings.width, self.settings.height) {
            return Err(Error("a picture of another size".into()));
        }
        let key = key || self.before.is_none();
        let allowed = self.allowed();
        let changed = self.changed(&bitmap, key);
        let mut parts = Vec::new();
        if !changed.is_empty() {
            loop {
                let (made, coarse) = compress(self.grid, &bitmap, &changed, self.level);
                let over = size(&made) / allowed;
                if over <= 1.0 || self.level + 1 == LEVELS.len() {
                    self.note(&changed, &coarse, self.level);
                    parts = made;
                    if over < 0.3 {
                        self.level = self.level.saturating_sub(1);
                    }
                    break;
                }
                let steps = if over > 3.0 { 2 } else { 1 };
                self.level = (self.level + steps).min(LEVELS.len() - 1);
            }
        }
        // Whatever stands still becomes as sharp as it can be.
        let left = allowed - size(&parts);
        if changed.len() * 8 <= self.grid.tiles() && left > 0.0 {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let many = (left / 4000.0).ceil() as usize;
            let coarse: Vec<usize> = (0..self.grid.tiles())
                .filter(|t| self.sent[*t] > 0 && changed.binary_search(t).is_err())
                .take(many)
                .collect();
            if !coarse.is_empty() {
                let (made, _) = compress(self.grid, &bitmap, &coarse, 0);
                self.note(&coarse, &[], 0);
                parts.extend(made);
            }
        }
        self.room -= size(&parts);
        self.before = Some(bitmap);
        let mut data = vec![u8::from(key), u8::try_from(parts.len()).unwrap_or(0)];
        for part in parts {
            data.extend(u32::try_from(part.len()).unwrap_or(0).to_le_bytes());
            data.extend(part);
        }
        Ok(Packet { data, key })
    }

    fn unfinished(&self) -> Option<bool> {
        Some(self.sent.iter().any(|s| *s > 0))
    }
}

pub struct TileDecoder {
    grid: Grid,
    bitmap: Arc<Bitmap>,
    begun: bool,
}

impl TileDecoder {
    pub fn new(width: u32, height: u32) -> Result<Self, Error> {
        Ok(Self {
            grid: Grid::new(width, height)?,
            bitmap: Arc::new(Bitmap::new(width, height)),
            begun: false,
        })
    }

    fn read(&mut self, data: &[u8]) -> Option<()> {
        let mut from = Read(data);
        self.begun |= from.byte()? == 1;
        if !self.begun {
            return None;
        }
        // The picture before may still be shown.
        let bitmap = Arc::make_mut(&mut self.bitmap);
        let mut tile = Tile::new();
        // More than any tile takes, and its number.
        let most = self.grid.tiles() * (SIDE * SIDE * 8 + 1024);
        for _ in 0..from.byte()? {
            let length = from.bytes(4)?.first_chunk().copied()?;
            let part = from.bytes(u32::from_le_bytes(length) as usize)?;
            let part = decompress_to_vec_with_limit(part, most).ok()?;
            let mut part = Read(&part);
            while !part.0.is_empty() {
                let number = part.bytes(2)?.first_chunk().copied()?;
                let number = usize::from(u16::from_le_bytes(number));
                if number >= self.grid.tiles() {
                    return None;
                }
                (.., tile.width, tile.height) = self.grid.place(number);
                read(&mut tile, &mut part)?;
                self.grid.put(number, &tile, bitmap);
            }
        }
        Some(())
    }
}

impl Decoder for TileDecoder {
    fn name(&self) -> String {
        NAME.into()
    }

    fn hardware(&self) -> bool {
        false
    }

    fn decode(&mut self, data: &[u8]) -> Result<Option<Pixels>, Error> {
        self.read(data)
            .ok_or_else(|| Error("a picture that cannot be read".into()))?;
        Ok(Some(Pixels::Memory(self.bitmap.clone())))
    }
}

/// A picture on its own, as well as can be within about so many bytes.
pub fn alone(bitmap: &Bitmap, bytes: usize) -> Result<Vec<u8>, Error> {
    let mut encoder = TileEncoder::new(Settings {
        width: bitmap.width,
        height: bitmap.height,
        bits_per_second: u32::try_from(bytes * 8).unwrap_or(u32::MAX),
        frames_per_second: 1,
    })?;
    encoder.room = 0.0;
    let picture = Picture {
        width: bitmap.width,
        height: bitmap.height,
        changed_us: 0,
        captured_us: 0,
        pixels: Pixels::Memory(Arc::new(bitmap.clone())),
    };
    encoder.encode(&picture, true).map(|p| p.data)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    const SIZE: (u32, u32) = (300, 200);

    fn settings(bits_per_second: u32) -> Settings {
        Settings {
            width: SIZE.0,
            height: SIZE.1,
            bits_per_second,
            frames_per_second: 10,
        }
    }

    fn picture(draw: impl Fn(u32, u32) -> [u8; 3]) -> Picture {
        let mut bitmap = Bitmap::new(SIZE.0, SIZE.1);
        for (i, pixel) in (0..).zip(bitmap.data.as_chunks_mut::<4>().0) {
            let [b, g, r] = draw(i % SIZE.0, i / SIZE.0);
            *pixel = [b, g, r, 255];
        }
        Picture {
            width: SIZE.0,
            height: SIZE.1,
            changed_us: 0,
            captured_us: 0,
            pixels: Pixels::Memory(Arc::new(bitmap)),
        }
    }

    fn text(x: u32, y: u32) -> [u8; 3] {
        if (x * 7 + y * 3) % 11 < 4 {
            [30, 20, 40]
        } else {
            [250, 251, 252]
        }
    }

    #[allow(clippy::cast_possible_truncation)]
    fn photograph(x: u32, y: u32) -> [u8; 3] {
        [(x * 255 / 300) as u8, (y + x / 9) as u8, (x ^ y) as u8]
    }

    fn apart(a: &Pixels, b: &Picture) -> u32 {
        let (a, b) = (a.to_memory().unwrap(), b.pixels.to_memory().unwrap());
        let sum: u32 = a
            .data
            .iter()
            .zip(&b.data)
            .map(|(a, b)| u32::from(a.abs_diff(*b)))
            .sum();
        sum / (SIZE.0 * SIZE.1)
    }

    #[test]
    fn text_is_what_it_was_and_photographs_nearly() {
        let mut encoder = TileEncoder::new(settings(80_000_000)).unwrap();
        let mut decoder = TileDecoder::new(SIZE.0, SIZE.1).unwrap();
        for (draw, most) in [(text as fn(u32, u32) -> [u8; 3], 0), (photograph, 6)] {
            let picture = picture(draw);
            let packet = encoder.encode(&picture, false).unwrap();
            let pixels = decoder.decode(&packet.data).unwrap().unwrap();
            let apart = apart(&pixels, &picture);
            assert!(apart <= most, "{apart} apart");
        }
    }

    #[test]
    fn only_what_changed_is_sent() {
        let mut encoder = TileEncoder::new(settings(80_000_000)).unwrap();
        let mut decoder = TileDecoder::new(SIZE.0, SIZE.1).unwrap();
        let first = encoder.encode(&picture(photograph), false).unwrap();
        assert!(first.key);
        decoder.decode(&first.data).unwrap();
        let same = encoder.encode(&picture(photograph), false).unwrap();
        assert!(!same.key && same.data.len() < 1000);
        // One pixel, in the last tile.
        let next = picture(|x, y| {
            if (x, y) == (299, 199) {
                [0; 3]
            } else {
                text(x, y)
            }
        });
        encoder.encode(&picture(text), true).unwrap();
        let one = encoder.encode(&next, false).unwrap();
        assert!(one.data.len() < 1000, "{}", one.data.len());
        assert!(encoder.encode(&next, true).unwrap().data.len() > one.data.len());
    }

    /// Coarser while there is no room, and as it was when there is again.
    #[test]
    fn it_keeps_to_the_line_and_becomes_sharp() {
        let mut encoder = TileEncoder::new(settings(120_000)).unwrap();
        let mut decoder = TileDecoder::new(SIZE.0, SIZE.1).unwrap();
        encoder.room = 0.0;
        let picture = picture(photograph);
        let packet = encoder.encode(&picture, false).unwrap();
        assert!(packet.data.len() < 3_000, "{}", packet.data.len());
        let coarse = apart(&decoder.decode(&packet.data).unwrap().unwrap(), &picture);
        assert_eq!(encoder.unfinished(), Some(true));
        encoder.set_rate(80_000_000, 10);
        encoder.room = 1e7;
        let packet = encoder.encode(&picture, false).unwrap();
        let sharp = apart(&decoder.decode(&packet.data).unwrap().unwrap(), &picture);
        assert_eq!(encoder.unfinished(), Some(false));
        assert!(sharp < coarse && sharp <= 6, "{coarse}, then {sharp}");
    }

    /// How fast it is and how small, with `--ignored --no-capture`: the pattern,
    /// all of which moves, is the worst there is.
    #[test]
    #[ignore = "measures"]
    fn how_long_it_takes() {
        use capture::Source;
        let size = (1920, 1080);
        for bits_per_second in [30_000_000, 8_000_000, 1_500_000] {
            let mut pattern = capture::pattern::Pattern::new(size.0, size.1);
            let mut encoder = TileEncoder::new(Settings {
                width: size.0,
                height: size.1,
                bits_per_second,
                frames_per_second: 15,
            })
            .unwrap();
            let mut decoder = TileDecoder::new(size.0, size.1).unwrap();
            let (mut encoding, mut decoding, mut bytes) = (0, 0, 0);
            for _ in 0..30 {
                let next = pattern.next(std::time::Duration::from_secs(1)).unwrap();
                let began = Instant::now();
                let packet = encoder.encode(&next.picture.unwrap(), false).unwrap();
                encoding += began.elapsed().as_millis();
                bytes += packet.data.len();
                let began = Instant::now();
                decoder.decode(&packet.data).unwrap();
                decoding += began.elapsed().as_millis();
            }
            println!(
                "{bits_per_second}: {} ms, {} ms, {} KB, level {}",
                encoding / 30,
                decoding / 30,
                bytes / 30_000,
                encoder.level
            );
        }
    }

    /// Whatever arrives, it is read or refused.
    #[test]
    fn nonsense_is_refused() {
        let mut encoder = TileEncoder::new(settings(80_000_000)).unwrap();
        let good = encoder.encode(&picture(photograph), true).unwrap().data;
        let decode = |data: &[u8]| {
            TileDecoder::new(SIZE.0, SIZE.1)
                .unwrap()
                .decode(data)
                .is_ok()
        };
        assert!(decode(&good));
        assert!(!decode(&[]) && !decode(&[0, 0]) && !decode(&good[..good.len() / 2]));
        for (i, change) in (0..good.len()).step_by(97).zip((1..=255).cycle()) {
            let mut bad = good.clone();
            bad[i] ^= change;
            let _ = decode(&bad);
        }
        for tile in [
            &[0, 0, 9][..],
            &[0xff, 0xff, 0],
            &[0, 0, 1, 255, 1],
            &[0, 0, 2, 65],
        ] {
            let part = compress_to_vec(tile, 1);
            let length = u32::try_from(part.len()).unwrap().to_le_bytes();
            assert!(!decode(&[&[1, 1][..], &length, &part].concat()));
        }
        assert!(TileDecoder::new(0, 5).is_err() && TileDecoder::new(65_000, 65_000).is_err());
    }
}
