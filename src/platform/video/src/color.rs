// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Between the colors of screens and those of video: blue, green and red with
//! all 256 steps each, and NV12, BT.709 with the steps from 16 to 235.
//!
//! In memory, for when there is no graphics adapter to do it.

use std::thread;

use capture::Bitmap;

/// Rows that are worth a thread of their own.
const ROWS: usize = 256;

fn clamp(v: i32) -> u8 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let v = v.clamp(0, 255) as u8;
    v
}

/// Rounds up to what video can have: its colors are shared by four pixels.
#[cfg(any(windows, target_os = "linux", target_os = "macos", test))]
pub fn even(v: u32) -> u32 {
    v.next_multiple_of(2)
}

fn threads(rows: usize) -> usize {
    let most = thread::available_parallelism().map_or(1, usize::from);
    (rows / ROWS).clamp(1, most.min(4))
}

/// One pixel's brightness.
#[cfg(any(windows, target_os = "linux", target_os = "macos", test))]
fn luma(p: [u8; 4]) -> u8 {
    let [b, g, r, _] = p.map(i32::from);
    clamp(((47 * r + 157 * g + 16 * b + 128) >> 8) + 16)
}

/// The size in bytes of an NV12 picture whose rows are `row` bytes.
#[cfg(any(windows, target_os = "linux", target_os = "macos", test))]
pub fn nv12_size(row: usize, height: u32) -> usize {
    row * height as usize * 3 / 2
}

/// Writes a picture as NV12 of the next even size, without gaps.
#[cfg(any(windows, target_os = "linux", target_os = "macos", test))]
pub fn to_nv12(from: &Bitmap, to: &mut [u8]) {
    let (width, height) = (from.width as usize, from.height as usize);
    let (w, h) = (width.next_multiple_of(2), height.next_multiple_of(2));
    let (y_plane, uv_plane) = to.split_at_mut(w * h);
    let line = |y: usize| {
        let start = y.min(height - 1) * from.row();
        from.data[start..start + from.row()].as_chunks::<4>().0
    };
    // Whole pairs of rows to each thread.
    let rows = h.div_ceil(threads(h)).next_multiple_of(2);
    thread::scope(|scope| {
        let parts = y_plane
            .chunks_mut(rows * w)
            .zip(uv_plane.chunks_mut(rows / 2 * w));
        for (i, (ys, uvs)) in parts.enumerate() {
            let line = &line;
            scope.spawn(move || {
                for (y, row) in ys.chunks_exact_mut(w).enumerate() {
                    let from = line(i * rows + y);
                    for (to, p) in row.iter_mut().zip(from) {
                        *to = luma(*p);
                    }
                    if w > width {
                        row[w - 1] = row[width - 1];
                    }
                }
                for (y, row) in uvs.chunks_exact_mut(w).enumerate() {
                    let (a, b) = (line(i * rows + y * 2), line(i * rows + y * 2 + 1));
                    for (x, to) in row.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                        let (x, next) = (x * 2, (x * 2 + 1).min(width - 1));
                        let sum = |c: usize| {
                            i32::from(a[x][c])
                                + i32::from(a[next][c])
                                + i32::from(b[x][c])
                                + i32::from(b[next][c])
                        };
                        let (b, g, r) = (sum(0), sum(1), sum(2));
                        *to = [
                            clamp(((-26 * r - 86 * g + 112 * b + 512) >> 10) + 128),
                            clamp(((112 * r - 102 * g - 10 * b + 512) >> 10) + 128),
                        ];
                    }
                }
            });
        }
    });
}

/// One pixel, from its brightness and its color.
fn pixel(light: u8, u: u8, v: u8) -> [u8; 4] {
    let c = 298 * (i32::from(light) - 16) + 128;
    let (u, v) = (i32::from(u) - 128, i32::from(v) - 128);
    [
        clamp((c + 541 * u) >> 8),
        clamp((c - 55 * u - 136 * v) >> 8),
        clamp((c + 459 * v) >> 8),
        255,
    ]
}

/// Makes a picture row by row, on several threads if it is large.
fn rows(width: u32, height: u32, row: impl Fn(usize, &mut [[u8; 4]]) + Sync) -> Bitmap {
    let mut bitmap = Bitmap::new(width, height);
    let bytes = bitmap.row();
    let part = (height as usize).div_ceil(threads(height as usize));
    let row = &row;
    thread::scope(|scope| {
        for (i, to) in bitmap.data.chunks_mut(part * bytes).enumerate() {
            scope.spawn(move || {
                for (y, to) in to.chunks_exact_mut(bytes).enumerate() {
                    row(i * part + y, to.as_chunks_mut::<4>().0);
                }
            });
        }
    });
    bitmap
}

/// Reads an NV12 picture whose rows of brightness and of colors have so many
/// bytes each.
#[cfg(any(windows, target_os = "linux", target_os = "macos", test))]
pub fn from_nv12(planes: [&[u8]; 2], row: [usize; 2], width: u32, height: u32) -> Bitmap {
    rows(width, height, |y, to| {
        let light = &planes[0][y * row[0]..];
        let color = &planes[1][y / 2 * row[1]..];
        for (x, to) in to.iter_mut().enumerate() {
            *to = pixel(light[x], color[x & !1], color[x | 1]);
        }
    })
}

/// Reads a picture whose brightness and colors are in planes of their own, with
/// rows of so many bytes each.
#[cfg(any(feature = "openh264", test))]
pub fn from_i420(planes: [&[u8]; 3], row: [usize; 3], width: u32, height: u32) -> Bitmap {
    rows(width, height, |y, to| {
        let line = |plane: usize, y: usize| &planes[plane][y * row[plane]..];
        let (light, u, v) = (line(0, y), line(1, y / 2), line(2, y / 2));
        for (x, to) in to.iter_mut().enumerate() {
            *to = pixel(light[x], u[x / 2], v[x / 2]);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_come_back() {
        for (width, height) in [(64, 48), (31, 17), (640, 1100)] {
            let mut bitmap = Bitmap::new(width, height);
            let colors = [[0, 0, 0], [255; 3], [0, 0, 255], [255, 0, 0], [20, 200, 90]];
            let row = bitmap.row();
            for (y, line) in bitmap.data.chunks_exact_mut(row).enumerate() {
                for (x, p) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    p[..3].copy_from_slice(&colors[(x / 8 + y / 8) % colors.len()]);
                    p[3] = 255;
                }
            }
            let (w, h) = (even(width) as usize, even(height));
            let mut nv12 = vec![0; nv12_size(w, h)];
            to_nv12(&bitmap, &mut nv12);
            let back = from_nv12([&nv12, &nv12[w * h as usize..]], [w; 2], width, height);
            for (a, b) in bitmap.data.iter().zip(&back.data) {
                assert!(a.abs_diff(*b) <= 4, "{a} {b} at {width} x {height}");
            }
            // The same with its colors apart.
            let (light, both) = nv12.split_at(w * h as usize);
            let both = both.as_chunks::<2>().0;
            let [u, v]: [Vec<u8>; 2] = [0, 1].map(|i| both.iter().map(|c| c[i]).collect());
            let planes = [light, &u, &v];
            assert_eq!(from_i420(planes, [w, w / 2, w / 2], width, height), back);
        }
    }
}
