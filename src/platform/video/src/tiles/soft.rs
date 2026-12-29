// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Tiles of photographs and gradients: brightness and color, as waves of which
//! the finest are kept least well.

use std::{f32::consts::PI, sync::LazyLock};

use super::{Read, SIDE, Tile};

const BLOCK: usize = 8;
const CELLS: usize = BLOCK * BLOCK;
/// Ends a block; before it come pairs of how many are zero and what follows.
const END: u8 = 64;

/// The waves, one row each.
static WAVES: LazyLock<[[f32; BLOCK]; BLOCK]> = LazyLock::new(|| {
    let mut waves = [[0.0; BLOCK]; BLOCK];
    #[allow(clippy::cast_precision_loss)]
    for (u, wave) in waves.iter_mut().enumerate() {
        let scale = if u == 0 { 0.125f32 } else { 0.25 }.sqrt();
        for (x, v) in wave.iter_mut().enumerate() {
            *v = scale * ((2 * x + 1) as f32 * u as f32 * PI / 16.0).cos();
        }
    }
    waves
});

/// From the longest waves to the shortest.
static ORDER: LazyLock<[usize; CELLS]> = LazyLock::new(|| {
    let mut order = std::array::from_fn(|i| i);
    order.sort_by_key(|i| (i / BLOCK + i % BLOCK, i / BLOCK));
    order
});

/// How coarse each wave of a block is.
fn steps(step: f32) -> [f32; CELLS] {
    #[allow(clippy::cast_precision_loss)]
    std::array::from_fn(|i| step * (1.0 + 0.3 * (i / BLOCK + i % BLOCK) as f32))
}

type Block = [f32; CELLS];

/// Multiplies with the waves and turns the block over, which done twice is
/// both ways.
fn turn(block: &Block, back: bool) -> Block {
    let waves = &*WAVES;
    let mut out = [0.0; CELLS];
    for y in 0..BLOCK {
        for u in 0..BLOCK {
            let mut sum = 0.0;
            for x in 0..BLOCK {
                let wave = if back { waves[x][u] } else { waves[u][x] };
                sum += block[y * BLOCK + x] * wave;
            }
            out[u * BLOCK + y] = sum;
        }
    }
    out
}

/// One value for each pixel, or for each four.
struct Plane {
    side: (usize, usize),
    values: Vec<f32>,
}

impl Plane {
    fn new(side: (usize, usize)) -> Self {
        Self {
            side,
            values: vec![0.0; side.0 * side.1],
        }
    }

    fn halved(&self) -> Self {
        let (w, h) = self.side;
        let mut half = Self::new((w.div_ceil(2), h.div_ceil(2)));
        for y in 0..half.side.1 {
            for x in 0..half.side.0 {
                let (right, below) = ((2 * x + 1).min(w - 1), (2 * y + 1).min(h - 1));
                let sum = self.values[2 * y * w + 2 * x]
                    + self.values[2 * y * w + right]
                    + self.values[below * w + 2 * x]
                    + self.values[below * w + right];
                half.values[y * half.side.0 + x] = sum / 4.0;
            }
        }
        half
    }

    fn write(&self, step: f32, out: &mut Vec<u8>) {
        let (w, h) = self.side;
        let steps = steps(step);
        let mut before = 0;
        for top in (0..h).step_by(BLOCK) {
            for left in (0..w).step_by(BLOCK) {
                // What is beyond the edge goes on as the edge is.
                let block = std::array::from_fn(|i| {
                    let (x, y) = (left + i % BLOCK, top + i / BLOCK);
                    self.values[y.min(h - 1) * w + x.min(w - 1)]
                });
                let waves = turn(&turn(&block, false), false);
                let mut zeros = 0;
                for (place, &i) in ORDER.iter().enumerate() {
                    #[allow(clippy::cast_possible_truncation)]
                    let mut value = (waves[i] / steps[i]).round() as i32;
                    if place == 0 {
                        // Neighbors are of much the same brightness.
                        (value, before) = (value - before, value);
                    }
                    if value == 0 {
                        zeros += 1;
                    } else {
                        out.push(zeros);
                        zeros = 0;
                        write_number(value, out);
                    }
                }
                out.push(END);
            }
        }
    }

    fn read(side: (usize, usize), step: f32, from: &mut Read<'_>) -> Option<Self> {
        let mut plane = Self::new(side);
        let (w, h) = side;
        let steps = steps(step);
        let mut before = 0i32;
        for top in (0..h).step_by(BLOCK) {
            for left in (0..w).step_by(BLOCK) {
                let mut waves = [0.0; CELLS];
                let mut place = 0;
                let mut first = 0;
                loop {
                    let zeros = from.byte()?;
                    if zeros == END {
                        break;
                    }
                    place += usize::from(zeros);
                    let i = *ORDER.get(place)?;
                    let value = read_number(from)?;
                    if place == 0 {
                        first = value;
                    } else {
                        #[allow(clippy::cast_precision_loss)]
                        let value = value as f32;
                        waves[i] = value * steps[i];
                    }
                    place += 1;
                }
                before = before.checked_add(first)?;
                #[allow(clippy::cast_precision_loss)]
                let first = before as f32;
                waves[0] = first * steps[0];
                let block = turn(&turn(&waves, true), true);
                for y in top..(top + BLOCK).min(h) {
                    for x in left..(left + BLOCK).min(w) {
                        plane.values[y * w + x] = block[(y - top) * BLOCK + x - left];
                    }
                }
            }
        }
        Some(plane)
    }
}

/// Small ones are one byte, whichever their sign.
fn write_number(value: i32, out: &mut Vec<u8>) {
    let mut rest = ((value << 1) ^ (value >> 31)).cast_unsigned();
    while rest >= 0x80 {
        #[allow(clippy::cast_possible_truncation)]
        out.push(rest as u8 | 0x80);
        rest >>= 7;
    }
    #[allow(clippy::cast_possible_truncation)]
    out.push(rest as u8);
}

fn read_number(from: &mut Read<'_>) -> Option<i32> {
    let mut value = 0u32;
    for shift in (0..28).step_by(7) {
        let byte = from.byte()?;
        value |= u32::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return Some((value >> 1).cast_signed() ^ -(value & 1).cast_signed());
        }
    }
    None
}

/// Writes a tile. With `whole` each pixel has a color of its own.
pub fn write(tile: &Tile, step: f32, whole: bool, out: &mut Vec<u8>) {
    let side = (tile.width, tile.height);
    let mut planes = [Plane::new(side), Plane::new(side), Plane::new(side)];
    for (i, color) in tile.pixels().iter().enumerate() {
        let [b, g, r] = [color & 0xff, color >> 8 & 0xff, color >> 16 & 0xff];
        #[allow(clippy::cast_precision_loss)]
        let [b, g, r] = [b as f32, g as f32, r as f32];
        let light = 0.299 * r + 0.587 * g + 0.114 * b;
        planes[0].values[i] = light - 128.0;
        planes[1].values[i] = (b - light) * 0.564;
        planes[2].values[i] = (r - light) * 0.713;
    }
    let [light, blue, red] = planes;
    light.write(step, out);
    for color in [blue, red] {
        let color = if whole { color } else { color.halved() };
        color.write(step * 1.4, out);
    }
}

pub fn read(tile: &mut Tile, step: f32, whole: bool, from: &mut Read<'_>) -> Option<()> {
    let side = (tile.width, tile.height);
    let half = (side.0.div_ceil(2), side.1.div_ceil(2));
    let part = if whole { side } else { half };
    let light = Plane::read(side, step, from)?;
    let blue = Plane::read(part, step * 1.4, from)?;
    let red = Plane::read(part, step * 1.4, from)?;
    for y in 0..side.1 {
        for x in 0..side.0 {
            let at = if whole {
                y * part.0 + x
            } else {
                y / 2 * part.0 + x / 2
            };
            let light = light.values[y * side.0 + x] + 128.0;
            let r = light + red.values[at] / 0.713;
            let b = light + blue.values[at] / 0.564;
            let g = (light - 0.299 * r - 0.114 * b) / 0.587;
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let [b, g, r] = [b, g, r].map(|v| v.round().clamp(0.0, 255.0) as u32);
            tile.colors[y * side.0 + x] = r << 16 | g << 8 | b;
        }
    }
    Some(())
}

const _: () = assert!(SIDE.is_multiple_of(BLOCK * 2));
