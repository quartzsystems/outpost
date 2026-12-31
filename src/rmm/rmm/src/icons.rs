// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The icon of a Communicator policy, drawn small from what was uploaded. What
//! was uploaded itself is not kept: browsers and devices only ever get a PNG
//! made here.

use std::io::Cursor;

use resvg::{
    tiny_skia::{Pixmap, Transform},
    usvg::{self, ImageHrefResolver, Options, Resolvers},
};

/// The largest file that is taken: 256 KiB.
pub const MAX_UPLOAD_BYTES: usize = 256 * 1024;
/// How wide and high the icon is, in pixels: enough for a tray at four times
/// the usual size, and small enough for one message to an agent.
pub const SIDE: u32 = 64;
/// The largest picture that is unpacked, in pixels on a side.
const MAX_SIDE: u32 = 2048;

const NOT_ONE: &str = "The file is not a PNG or SVG picture.";
const TOO_LARGE: &str = "The picture is wider or higher than 2048 pixels.";

/// Premultiplied RGBA.
struct Pixels {
    width: u32,
    height: u32,
    data: Vec<u8>,
}

/// Draws an uploaded PNG or SVG as a square PNG of [`SIDE`]. The error is for
/// people. Takes a moment: not for a thread that others wait for.
pub fn draw(file: &[u8]) -> Result<Vec<u8>, &'static str> {
    let square = if file.starts_with(b"\x89PNG\r\n\x1a\n") {
        fit(&unpack(file)?)
    } else {
        svg(file)?
    };
    pack(square).map_err(|_| NOT_ONE)
}

fn unpack(file: &[u8]) -> Result<Pixels, &'static str> {
    let limits = png::Limits { bytes: 64 << 20 };
    let mut decoder = png::Decoder::new_with_limits(Cursor::new(file), limits);
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|_| NOT_ONE)?;
    let (width, height) = reader.info().size();
    if width > MAX_SIDE || height > MAX_SIDE {
        return Err(TOO_LARGE);
    }
    let mut raw = vec![0; reader.output_buffer_size().ok_or(NOT_ONE)?];
    let info = reader.next_frame(&mut raw).map_err(|_| NOT_ONE)?;
    raw.truncate(info.buffer_size());
    let of = |v: u8, a: u8| (u16::from(v) * u16::from(a) / 255) as u8;
    let rgba = |r, g, b, a| [of(r, a), of(g, a), of(b, a), a];
    let data = match info.color_type {
        png::ColorType::Rgba => raw
            .as_chunks()
            .0
            .iter()
            .flat_map(|&[r, g, b, a]| rgba(r, g, b, a))
            .collect(),
        png::ColorType::Rgb => raw
            .as_chunks()
            .0
            .iter()
            .flat_map(|&[r, g, b]| rgba(r, g, b, 255))
            .collect(),
        png::ColorType::GrayscaleAlpha => raw
            .as_chunks()
            .0
            .iter()
            .flat_map(|&[v, a]| rgba(v, v, v, a))
            .collect(),
        png::ColorType::Grayscale => raw.iter().flat_map(|&v| rgba(v, v, v, 255)).collect(),
        png::ColorType::Indexed => return Err(NOT_ONE),
    };
    Ok(Pixels {
        width,
        height,
        data,
    })
}

/// The picture in the middle of a square of [`SIDE`]: every pixel is the
/// average of what it covers.
fn fit(p: &Pixels) -> Vec<u8> {
    let side = f64::from(SIDE);
    let scale = f64::from(p.width.max(p.height)) / side;
    let left = (side - f64::from(p.width) / scale) / 2.0;
    let top = (side - f64::from(p.height) / scale) / 2.0;
    // What a pixel of the square covers along one axis: which of the
    // picture's, and how much of each.
    let covered = |at: u32, start: f64, size: u32| {
        let from = (f64::from(at) - start) * scale;
        let to = from + scale;
        let first = from.max(0.0).floor() as u32;
        let last = to.min(f64::from(size)).max(0.0).ceil() as u32;
        (first..last).map(move |i| {
            let i_from = f64::from(i);
            (i, (to.min(i_from + 1.0) - from.max(i_from)).max(0.0))
        })
    };
    let mut out = Vec::with_capacity((SIDE * SIDE * 4) as usize);
    for y in 0..SIDE {
        for x in 0..SIDE {
            let mut sum = [0.0; 4];
            for (py, high) in covered(y, top, p.height) {
                for (px, wide) in covered(x, left, p.width) {
                    let i = (py as usize * p.width as usize + px as usize) * 4;
                    for (s, v) in sum.iter_mut().zip(&p.data[i..i + 4]) {
                        *s += f64::from(*v) * high * wide;
                    }
                }
            }
            out.extend(sum.map(|s| (s / (scale * scale)).round().clamp(0.0, 255.0) as u8));
        }
    }
    out
}

fn svg(file: &[u8]) -> Result<Vec<u8>, &'static str> {
    // Nothing but what is in the file itself, and no pictures in that.
    let nothing_else = Resolvers {
        image_href: ImageHrefResolver {
            resolve_data: Box::new(|_, _, _, _| None),
            resolve_string: Box::new(|_, _, _| None),
        },
    };
    let options = Options::default();
    let tree = usvg::Tree::from_data(file, &options, &nothing_else).map_err(|_| NOT_ONE)?;
    let size = tree.size();
    let side = SIDE as f32;
    let scale = side / size.width().max(size.height());
    let place = Transform::from_scale(scale, scale).post_translate(
        (side - size.width() * scale) / 2.0,
        (side - size.height() * scale) / 2.0,
    );
    let mut pixmap = Pixmap::new(SIDE, SIDE).ok_or(NOT_ONE)?;
    resvg::render(&tree, place, &mut pixmap.as_mut());
    Ok(pixmap.take())
}

fn pack(mut premultiplied: Vec<u8>) -> Result<Vec<u8>, png::EncodingError> {
    for [r, g, b, a] in premultiplied.as_chunks_mut().0 {
        for v in [r, g, b] {
            let full = u16::from(*v) * 255 / u16::from(*a).max(1);
            *v = full.min(255) as u8;
        }
    }
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, SIDE, SIDE);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::High);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&premultiplied)?;
    writer.finish()?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn picture(width: u32, height: u32, of: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        let mut writer = encoder.write_header().unwrap();
        let data: Vec<u8> = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .flat_map(|(x, y)| of(x, y))
            .collect();
        writer.write_image_data(&data).unwrap();
        writer.finish().unwrap();
        out
    }

    fn pixel(icon: &[u8], x: u32, y: u32) -> [u8; 4] {
        let p = unpack(icon).unwrap();
        assert_eq!((p.width, p.height), (SIDE, SIDE));
        let i = ((y * SIDE + x) * 4) as usize;
        p.data[i..i + 4].try_into().unwrap()
    }

    #[test]
    fn a_png_of_any_size_becomes_a_small_square() {
        let red = [255, 0, 0, 255];
        for (width, height) in [(64, 64), (16, 16), (300, 300), (1024, 1024), (1, 1)] {
            let icon = draw(&picture(width, height, |_, _| red)).unwrap();
            for (x, y) in [(0, 0), (31, 31), (63, 63)] {
                assert_eq!(pixel(&icon, x, y), red, "{width}x{height}");
            }
        }
        // A wide one has nothing above and below.
        let wide = draw(&picture(200, 100, |_, _| red)).unwrap();
        assert_eq!(pixel(&wide, 32, 2), [0; 4]);
        assert_eq!(pixel(&wide, 32, 32), red);
        // The worst that can come out still fits into a message.
        let noise = picture(64, 64, |x, y| {
            let v = (x * 7919 + y * 104_729).wrapping_mul(2_654_435_761);
            let [r, g, b, a] = v.to_le_bytes();
            [r, g, b, a | 128]
        });
        assert!(draw(&noise).unwrap().len() < 20_000);
    }

    #[test]
    fn an_svg_is_drawn_without_reaching_for_anything() {
        let icon = draw(
            br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10">
                 <rect width="10" height="5" fill="#0000ff"/></svg>"##,
        )
        .unwrap();
        assert_eq!(pixel(&icon, 10, 10), [0, 0, 255, 255]);
        assert_eq!(pixel(&icon, 10, 60), [0; 4]);

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("inner.svg");
        let inner = r##"<svg xmlns="http://www.w3.org/2000/svg" width="9" height="9">
            <rect width="9" height="9" fill="#ff0000"/></svg>"##;
        std::fs::write(&file, inner).unwrap();
        let outer = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="9" height="9">
               <image href="{}" width="9" height="9"/></svg>"#,
            file.display()
        );
        assert_eq!(pixel(&draw(outer.as_bytes()).unwrap(), 30, 30), [0; 4]);
    }

    #[test]
    fn what_is_no_picture_is_refused() {
        assert_eq!(draw(b""), Err(NOT_ONE));
        assert_eq!(draw(b"GIF89a"), Err(NOT_ONE));
        assert_eq!(draw(b"\x89PNG\r\n\x1a\nnothing"), Err(NOT_ONE));
        assert_eq!(draw(b"<html></html>"), Err(NOT_ONE));
        let long = picture(2049, 1, |_, _| [0; 4]);
        assert_eq!(draw(&long), Err(TOO_LARGE));
        // One that unfolds into very much is given up on.
        let mut bomb = String::from("<!DOCTYPE s [<!ENTITY a0 \"aaaaaaaaaa\">");
        for i in 1..12 {
            let before = format!("&a{};", i - 1).repeat(10);
            bomb.push_str(&format!("<!ENTITY a{i} \"{before}\">"));
        }
        bomb.push_str("]><svg xmlns=\"http://www.w3.org/2000/svg\"><desc>&a11;</desc></svg>");
        assert_eq!(draw(bomb.as_bytes()), Err(NOT_ONE));
    }
}
