// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A moving picture that carries its number, so that whoever sees it can say
//! which one it is, and whether it is as it was made.

use std::{
    sync::Arc,
    thread::sleep,
    time::{Duration, Instant},
};

use crate::{Bitmap, Change, Cursor, Display, Error, Picture, Pixels, Shape, Source, now_us};

/// The number's bits and those of its check, in two rows of black and white
/// blocks large enough to outlive any encoder.
const BITS: u32 = 40;
const ACROSS: u32 = BITS / 2;
const BLOCK: u32 = 32;
/// Smaller, the blocks would be too small to be read.
pub const NARROWEST: u32 = ACROSS * 8;

fn check(number: u32) -> u64 {
    let [a, b, c, d] = number.to_be_bytes();
    u64::from(a.wrapping_mul(7) ^ b.wrapping_mul(13) ^ c.wrapping_mul(31) ^ d ^ 0xa5)
}

fn block(width: u32) -> u32 {
    (width / ACROSS).clamp(1, BLOCK)
}

/// Writes a number into the picture's top left corner.
pub fn stamp(bitmap: &mut Bitmap, number: u32) {
    let bits = u64::from(number) << 8 | check(number);
    let size = block(bitmap.width);
    let row = bitmap.row();
    for y in 0..(size * 2).min(bitmap.height) {
        let from = y as usize * row;
        for column in 0..ACROSS {
            let bit = y / size * ACROSS + column;
            let value = if bits >> bit & 1 == 1 { 0xff } else { 0 };
            let start = from + (column * size) as usize * 4;
            bitmap.data[start..start + size as usize * 4].fill(value);
        }
    }
}

/// The number in a picture, if it can be read and its check is right.
pub fn read(bitmap: &Bitmap) -> Option<u32> {
    read_smaller(bitmap, 1)
}

/// The same for one that was made so many times smaller.
pub fn read_smaller(bitmap: &Bitmap, by: u32) -> Option<u32> {
    let size = block(bitmap.width * by) / by.max(1);
    if size == 0 || bitmap.height < size * 2 || bitmap.width < NARROWEST / by {
        return None;
    }
    let mut bits = 0u64;
    for bit in 0..BITS {
        let x = (bit % ACROSS * size + size / 2) as usize;
        let y = (bit / ACROSS * size + size / 2) as usize;
        let green = bitmap.data[y * bitmap.row() + x * 4 + 1];
        bits |= u64::from(green > 127) << bit;
    }
    let number = u32::try_from(bits >> 8).ok()?;
    (bits & 0xff == check(number)).then_some(number)
}

/// 60 pictures a second.
const EVERY: Duration = Duration::from_micros(16_667);

pub struct Pattern {
    width: u32,
    height: u32,
    /// Twice as wide as the picture, which is a window that moves over it.
    ground: Bitmap,
    due: Instant,
    number: u32,
    limit: Option<u32>,
}

impl Pattern {
    pub fn new(width: u32, height: u32) -> Self {
        let width = width.clamp(NARROWEST, 7680);
        let height = height.clamp(120, 4320);
        let mut ground = Bitmap::new(width * 2, height);
        let row = ground.row();
        for (y, line) in ground.data.chunks_exact_mut(row).enumerate() {
            for (x, pixel) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                // Repeats after the picture's width. Bands, edges like those
                // of text, and slow gradients.
                let x = x % width as usize;
                let text = (y / 4 + x / 3 * 7) % 11 < 4 && y / 24 % 3 == 1;
                #[allow(clippy::cast_possible_truncation)]
                let value = [
                    (x * 255 / width as usize) as u8,
                    (y >> 2) as u8,
                    (x ^ y) as u8,
                ];
                pixel[..3].copy_from_slice(&if text { [235; 3] } else { value });
            }
        }
        Self {
            width,
            height,
            ground,
            due: Instant::now(),
            number: 0,
            limit: None,
        }
    }

    /// Stands still after so many pictures.
    #[must_use]
    pub fn still_after(mut self, pictures: u32) -> Self {
        self.limit = Some(pictures);
        self
    }

    pub fn display(&self) -> Display {
        Display {
            id: 1,
            name: "Test pattern".into(),
            x: 0,
            y: 0,
            width: self.width,
            height: self.height,
            primary: true,
        }
    }

    fn draw(&self, number: u32) -> Bitmap {
        let mut bitmap = Bitmap::new(self.width, self.height);
        let shift = (number * 4 % self.width) as usize * 4;
        let row = bitmap.row();
        let from = self.ground.data.chunks_exact(self.ground.row());
        for (to, from) in bitmap.data.chunks_exact_mut(row).zip(from) {
            to.copy_from_slice(&from[shift..shift + row]);
        }
        stamp(&mut bitmap, number);
        bitmap
    }
}

impl Source for Pattern {
    fn name(&self) -> &'static str {
        "Test pattern"
    }

    fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn next(&mut self, wait: Duration) -> Result<Change, Error> {
        let now = Instant::now();
        let left = self.due.saturating_duration_since(now);
        if self.limit.is_some_and(|l| self.number >= l) || left > wait {
            sleep(wait);
            return Ok(Change::default());
        }
        sleep(left);
        // One that was not asked for in time is not made up for.
        self.due = (self.due + EVERY).max(now);
        self.number += 1;
        let changed_us = now_us();
        let bitmap = self.draw(self.number);
        let shape = (self.number == 1).then(|| Shape {
            width: 8,
            height: 8,
            hot_x: 4,
            hot_y: 4,
            rgba: [255, 255, 255, 255].repeat(64),
        });
        Ok(Change {
            picture: Some(Picture {
                width: self.width,
                height: self.height,
                changed_us,
                captured_us: now_us(),
                pixels: Pixels::Memory(Arc::new(bitmap)),
            }),
            cursor: Some(Cursor {
                x: (self.number * 3 % self.width).cast_signed(),
                y: (self.height / 2).cast_signed(),
                visible: true,
            }),
            shape,
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn a_picture_carries_its_number() {
        let mut pattern = Pattern::new(640, 360);
        for expected in 1..=5 {
            let change = pattern.next(Duration::from_secs(1)).unwrap();
            let bitmap = change.picture.unwrap().pixels.to_memory().unwrap();
            assert_eq!(read(&bitmap), Some(expected));
        }
        let mut bitmap = Bitmap::new(NARROWEST, 120);
        for number in [0, 1, 0xdead_beef, u32::MAX] {
            stamp(&mut bitmap, number);
            assert_eq!(read(&bitmap), Some(number));
        }
        bitmap.data[4 * 4 * NARROWEST as usize..][..8 * 4].fill(0);
        assert_eq!(read(&bitmap), None);
    }

    #[test]
    fn it_stands_still_when_told_to() {
        let mut pattern = Pattern::new(200, 120).still_after(1);
        assert!(
            pattern
                .next(Duration::from_secs(1))
                .unwrap()
                .picture
                .is_some()
        );
        let next = pattern.next(Duration::from_millis(30)).unwrap();
        assert!(next.picture.is_none());
    }
}
