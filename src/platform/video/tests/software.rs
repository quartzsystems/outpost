// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What the encoders of devices make is read without any help of the system's.
//! The streams in `h264` are the test pattern, as encoders of Windows and one of
//! Linux wrote it:
//! for each picture its number, its size and what it was encoded to.

#![cfg(feature = "openh264")]
#![allow(clippy::unwrap_used, clippy::print_stderr)]

use std::{fs, path::Path, time::Instant};

use capture::pattern::read;
use video::{Codec, Decoder, decoder};

const SIZE: (u32, u32) = (322, 182);

fn number(from: &mut &[u8]) -> Option<u32> {
    let (number, rest) = from.split_first_chunk::<4>()?;
    *from = rest;
    Some(u32::from_le_bytes(*number))
}

/// Each picture's number and its data.
fn pictures(mut stream: &[u8]) -> Vec<(u32, &[u8])> {
    let mut all = Vec::new();
    while let Some(which) = number(&mut stream) {
        let size = number(&mut stream).unwrap() as usize;
        let (data, rest) = stream.split_at(size);
        stream = rest;
        all.push((which, data));
    }
    all
}

fn shows(decoder: &mut dyn Decoder, data: &[u8]) -> Option<u32> {
    let bitmap = decoder.decode(data).unwrap()?.to_memory().unwrap();
    assert_eq!((bitmap.width, bitmap.height), SIZE);
    read(&bitmap)
}

#[test]
fn what_devices_encode_is_read_picture_by_picture() {
    let all = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/h264");
    let mut count = 0;
    for file in fs::read_dir(all).unwrap() {
        let path = file.unwrap().path();
        let stream = fs::read(&path).unwrap();
        let pictures = pictures(&stream);
        assert_eq!(pictures.len(), 12);
        let mut decoder = decoder(Codec::H264, SIZE.0, SIZE.1, None, true).unwrap();
        let began = Instant::now();
        for (number, data) in &pictures {
            // None is held back for the next one.
            let shown = shows(&mut *decoder, data);
            assert_eq!(shown, Some(*number), "{}", path.display());
        }
        eprintln!("{} in {:?}", path.display(), began.elapsed());
        // From a picture that stands alone it begins anew.
        let mut decoder = video::decoder(Codec::H264, SIZE.0, SIZE.1, None, true).unwrap();
        for (number, data) in &pictures[8..] {
            assert_eq!(shows(&mut *decoder, data), Some(*number));
        }
        // What is broken fails, or is left out, and does not end the program.
        let half = &pictures[9].1[..pictures[9].1.len() / 2];
        let _ = decoder.decode(half);
        let _ = decoder.decode(b"\0\0\0\x01\x65 not a picture");
        count += 1;
    }
    assert!(count > 0);
}
