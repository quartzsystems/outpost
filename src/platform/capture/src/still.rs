// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A picture by itself, as PNG: every pixel is kept.

use std::io::Cursor;

use png::{BitDepth, ColorType, Compression, Decoder, Encoder, Limits, Transformations};

use crate::{Bitmap, Error};

/// Larger ones are not unpacked, in pixels: some are made to fill memory.
const MOST: u64 = 100_000_000;

fn failed(e: impl std::fmt::Display) -> Error {
    Error::Failed(format!("the picture cannot be read: {e}"))
}

impl Bitmap {
    /// Without the byte that means nothing.
    pub fn to_png(&self) -> Result<Vec<u8>, Error> {
        let mut rgb = Vec::with_capacity(self.data.len() / 4 * 3);
        for [b, g, r, _] in self.data.as_chunks::<4>().0 {
            rgb.extend([*r, *g, *b]);
        }
        let mut png = Vec::new();
        let mut encoder = Encoder::new(&mut png, self.width, self.height);
        encoder.set_color(ColorType::Rgb);
        encoder.set_depth(BitDepth::Eight);
        // Somebody waits for it.
        encoder.set_compression(Compression::Fast);
        let written = encoder
            .write_header()
            .and_then(|mut w| w.write_image_data(&rgb).and_then(|()| w.finish()));
        written.map_err(|e| Error::Failed(e.to_string()))?;
        Ok(png)
    }

    /// Where it is transparent, white is behind it.
    pub fn from_png(png: &[u8]) -> Result<Self, Error> {
        let mut decoder = Decoder::new_with_limits(Cursor::new(png), Limits { bytes: 1 << 26 });
        decoder.set_transformations(Transformations::normalize_to_color8());
        let mut reader = decoder.read_info().map_err(failed)?;
        let (width, height) = reader.info().size();
        if u64::from(width) * u64::from(height) > MOST {
            return Err(failed("it is too large"));
        }
        let size = reader.output_buffer_size();
        let mut data = vec![0; size.ok_or_else(|| failed("it is too large"))?];
        let frame = reader.next_frame(&mut data).map_err(failed)?;
        data.truncate(frame.buffer_size());
        let mut bitmap = Self::new(width, height);
        let over = |v: u8, a: u8| {
            let v = (u32::from(v) * u32::from(a) + 255 * u32::from(255 - a)) / 255;
            u8::try_from(v).unwrap_or(u8::MAX)
        };
        let pixels = data.chunks_exact(frame.color_type.samples());
        for (to, from) in bitmap.data.as_chunks_mut::<4>().0.iter_mut().zip(pixels) {
            let (r, g, b, a) = match *from {
                [v] => (v, v, v, 255),
                [v, a] => (v, v, v, a),
                [r, g, b] => (r, g, b, 255),
                [r, g, b, a] => (r, g, b, a),
                _ => return Err(failed("its colors are odd")),
            };
            *to = [over(b, a), over(g, a), over(r, a), 255];
        }
        Ok(bitmap)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn every_pixel_is_kept() {
        let mut bitmap = Bitmap::new(61, 23);
        for (i, v) in bitmap.data.iter_mut().enumerate() {
            *v = if i % 4 == 3 { 255 } else { (i * 7 % 256) as u8 };
        }
        let png = bitmap.to_png().unwrap();
        assert_eq!(Bitmap::from_png(&png).unwrap(), bitmap);
        assert!(Bitmap::from_png(&png[..png.len() / 2]).is_err());
        assert!(Bitmap::from_png(b"no picture").is_err());
    }

    #[test]
    fn other_kinds_can_be_read() {
        let mut png = Vec::new();
        let mut encoder = Encoder::new(&mut png, 2, 1);
        encoder.set_color(ColorType::Rgba);
        let mut writer = encoder.write_header().unwrap();
        writer
            .write_image_data(&[10, 20, 30, 255, 0, 0, 0, 0])
            .unwrap();
        writer.finish().unwrap();
        let read = Bitmap::from_png(&png).unwrap();
        assert_eq!(read.data, [30, 20, 10, 255, 255, 255, 255, 255]);
    }
}
