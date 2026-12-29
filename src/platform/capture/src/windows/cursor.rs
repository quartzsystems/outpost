// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What a cursor looks like, from the ways Windows has to say it.

use crate::Shape;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pixel {
    Clear,
    /// Red, green, blue and opacity.
    Color([u8; 4]),
    /// Turns what is under it into its opposite.
    Invert,
}

/// Nobody but the device knows what is under the cursor, so what inverts is
/// drawn black with a white edge: it is seen on everything.
pub fn shape(width: u32, height: u32, hot: (u32, u32), pixels: &[Pixel]) -> Shape {
    let (w, h) = (width as usize, height as usize);
    let at = |x: usize, y: usize| pixels.get(y * w + x).copied().unwrap_or(Pixel::Clear);
    let mut rgba = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            let edge = || {
                let rows = y.saturating_sub(1)..=(y + 1).min(h - 1);
                rows.flat_map(|y| (x.saturating_sub(1)..=(x + 1).min(w - 1)).map(move |x| (x, y)))
                    .any(|(x, y)| at(x, y) == Pixel::Invert)
            };
            rgba.extend(match at(x, y) {
                Pixel::Color(c) => c,
                Pixel::Invert => [0, 0, 0, 255],
                Pixel::Clear if edge() => [255; 4],
                Pixel::Clear => [0; 4],
            });
        }
    }
    Shape {
        width,
        height,
        hot_x: hot.0,
        hot_y: hot.1,
        rgba,
    }
}

/// Two masks of one bit a pixel, one after the other, `pitch` bytes a row.
pub fn monochrome(width: u32, height: u32, pitch: usize, masks: &[u8]) -> Vec<Pixel> {
    let second = height as usize * pitch;
    let bit = |from: usize, x: usize, y: usize| {
        let byte = masks.get(from + y * pitch + x / 8).copied().unwrap_or(0);
        byte >> (7 - x % 8) & 1 == 1
    };
    (0..height as usize)
        .flat_map(|y| (0..width as usize).map(move |x| (x, y)))
        .map(|(x, y)| match (bit(0, x, y), bit(second, x, y)) {
            (false, false) => Pixel::Color([0, 0, 0, 255]),
            (false, true) => Pixel::Color([255; 4]),
            (true, false) => Pixel::Clear,
            (true, true) => Pixel::Invert,
        })
        .collect()
}

/// Four bytes a pixel. With `masked` the last one says whether the pixel
/// replaces what is there or is combined with it.
pub fn colored(width: u32, height: u32, pitch: usize, bytes: &[u8], masked: bool) -> Vec<Pixel> {
    (0..height as usize)
        .flat_map(|y| (0..width as usize).map(move |x| y * pitch + x * 4))
        .map(|i| match bytes.get(i..i + 4) {
            Some(&[b, g, r, 0]) if masked => Pixel::Color([r, g, b, 255]),
            Some(&[0, 0, 0, _]) if masked => Pixel::Clear,
            Some(_) if masked => Pixel::Invert,
            Some(&[b, g, r, a]) => Pixel::Color([r, g, b, a]),
            _ => Pixel::Clear,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_inverts_is_seen_on_everything() {
        // Clear, inverted, clear; the second row is black, white, clear.
        let masks = [0b1110_0000, 0b0010_0000, 0b0100_0000, 0b0100_0000];
        let pixels = monochrome(3, 2, 1, &masks);
        let shape = shape(3, 2, (1, 1), &pixels);
        let (white, black) = ([255; 4], [0, 0, 0, 255]);
        let expected = [white, black, white, black, white, white].concat();
        assert_eq!(shape.rgba, expected);
        let pixels = colored(2, 1, 8, &[1, 2, 3, 0, 0, 0, 0, 255], true);
        assert!(pixels == [Pixel::Color([3, 2, 1, 255]), Pixel::Clear]);
    }
}
