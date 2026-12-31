// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The picture of the icon.

use std::io::Cursor;

/// Outpost's mark, drawn as a policy's own icon is.
const OUTPOST: &[u8] = include_bytes!("outpost.png");
/// As large as the server makes them, and then some.
const MOST: u32 = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    /// Four bytes a pixel: red, green, blue and alpha.
    pub rgba: Vec<u8>,
}

/// The policy's own, or Outpost's if it has none or that cannot be read.
pub fn picture(png: &[u8]) -> Option<Picture> {
    read(png).or_else(|| read(OUTPOST))
}

fn read(png: &[u8]) -> Option<Picture> {
    let limits = png::Limits { bytes: 1 << 20 };
    let mut decoder = png::Decoder::new_with_limits(Cursor::new(png), limits);
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let (width, height) = reader.info().size();
    if width > MOST || height > MOST {
        return None;
    }
    let mut rgba = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut rgba).ok()?;
    rgba.truncate(info.buffer_size());
    (info.color_type == png::ColorType::Rgba).then_some(Picture {
        width,
        height,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn what_is_no_picture_leaves_outposts() {
        let outpost = picture(&[]).unwrap();
        assert_eq!((outpost.width, outpost.height), (64, 64));
        assert_eq!(outpost.rgba.len(), 64 * 64 * 4);
        assert!(outpost.rgba.iter().any(|b| *b != 0));
        assert_eq!(picture(b"GIF89a").unwrap(), outpost);
    }
}
