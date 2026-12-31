// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What a Linux computer's graphics adapter or a Mac encodes and decodes comes
//! out as it was. Without one there is nothing to try; `OUTPOST_TEST_ADAPTER` says that
//! there is one.

#![cfg(any(target_os = "linux", target_os = "macos"))]
#![allow(clippy::unwrap_used, clippy::print_stderr)]

use std::{
    env, fs,
    path::Path,
    time::{Duration, Instant},
};

use capture::{
    Bitmap, Picture, Source,
    pattern::{Pattern, read},
};
use video::{Codec, Settings, decoder, encoder, encoders};

const PICTURES: u32 = 300;

fn is_expected() -> bool {
    env::var_os("OUTPOST_TEST_ADAPTER").is_some_and(|v| !v.is_empty())
}

fn next(pattern: &mut Pattern) -> Picture {
    loop {
        if let Some(picture) = pattern.next(Duration::from_millis(100)).unwrap().picture {
            return picture;
        }
    }
}

/// How far two pictures are apart in brightness, on average.
fn apart(a: &Bitmap, b: &Bitmap) -> f64 {
    let light = |p: &[u8; 4]| {
        let [b, g, r, _] = p.map(f64::from);
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };
    let (a_all, b_all) = (a.data.as_chunks::<4>().0, b.data.as_chunks::<4>().0);
    let pairs = a_all.iter().zip(b_all);
    let sum: f64 = pairs.map(|(a, b)| (light(a) - light(b)).abs()).sum();
    sum / f64::from(a.width * a.height)
}

fn round_trip((width, height): (u32, u32), software: bool) {
    let settings = Settings {
        width,
        height,
        bits_per_second: 12_000_000,
        frames_per_second: 60,
    };
    let mut encoder = encoder(settings, None, false, &[]).unwrap();
    // A Mac without any, like CI's, has one in software.
    assert!(encoder.hardware() || cfg!(target_os = "macos"));
    let mut decoder = decoder(Codec::H264, width, height, None, software).unwrap();
    let mut pattern = Pattern::new(width, height);
    let (mut encoding, mut decoding) = (Duration::ZERO, Duration::ZERO);
    let (mut bytes, mut keys, mut worst) = (0, Vec::new(), 0.0f64);
    for i in 0..PICTURES {
        let picture = next(&mut pattern);
        let original = picture.pixels.to_memory().unwrap();
        if i == 25 {
            encoder.set_rate(6_000_000, 60);
        }
        let began = Instant::now();
        let packet = encoder.encode(&picture, i == 0 || i == 20).unwrap();
        encoding += began.elapsed();
        bytes += packet.data.len();
        if packet.key {
            keys.push(i);
        }
        let began = Instant::now();
        let pixels = decoder.decode(&packet.data).unwrap();
        let pixels = pixels.unwrap_or_else(|| panic!("picture {i} is held back"));
        decoding += began.elapsed();
        let bitmap = pixels.to_memory().unwrap();
        assert_eq!((bitmap.width, bitmap.height), (width, height));
        // All of them would take long to look at.
        if i % 7 == 0 || i < 30 {
            assert_eq!(read(&bitmap), read(&original), "picture {i}");
            worst = worst.max(apart(&original, &bitmap));
        }
    }
    eprintln!(
        "{} -> {}, {width} x {height}: {:?} and {:?} a picture, {} bytes, {worst:.2} apart",
        encoder.name(),
        decoder.name(),
        encoding / PICTURES,
        decoding / PICTURES,
        bytes / PICTURES as usize,
    );
    assert!(worst < 6.0, "the pictures are {worst} steps apart");
    // Some drivers have to begin anew for another rate.
    keys.retain(|k| *k != 25);
    assert_eq!(keys, [0, 20], "key frames only when asked for");
}

#[test]
fn what_the_adapter_encodes_is_read_by_itself_and_by_others() {
    let all = encoders();
    eprintln!("{all:?}");
    if all.is_empty() {
        assert!(!is_expected(), "there is an adapter, and no encoder");
        return;
    }
    for size in [(1920, 1080), (1366, 768), (641, 363)] {
        #[cfg(feature = "openh264")]
        round_trip(size, true);
        let reads = decoder(Codec::H264, size.0, size.1, None, false);
        if reads.is_ok_and(|d| d.hardware()) {
            round_trip(size, false);
        }
    }
    let failed: Vec<String> = all.into_iter().map(|(name, _)| name).collect();
    let settings = Settings {
        width: 640,
        height: 360,
        bits_per_second: 1_000_000,
        frames_per_second: 30,
    };
    assert!(encoder(settings, None, false, &failed).is_err());
    #[cfg(target_os = "linux")]
    assert!(encoder(settings, None, true, &[]).is_err());
}

/// The streams of Windows' encoders, see `software.rs`.
#[test]
fn the_adapter_reads_what_other_devices_encode() {
    const SIZE: (u32, u32) = (322, 182);
    let made = || decoder(Codec::H264, SIZE.0, SIZE.1, None, false);
    if !made().is_ok_and(|d| d.hardware()) {
        assert!(!is_expected(), "there is an adapter, and no decoder");
        return;
    }
    let all = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/h264");
    for file in fs::read_dir(all).unwrap() {
        let path = file.unwrap().path();
        let stream = fs::read(&path).unwrap();
        let mut rest = &stream[..];
        let mut pictures = Vec::new();
        while let Some((head, more)) = rest.split_first_chunk::<8>() {
            let number = |i: usize| u32::from_le_bytes(head[i..i + 4].try_into().unwrap());
            let (data, after) = more.split_at(number(4) as usize);
            pictures.push((number(0), data));
            rest = after;
        }
        let mut decoder = made().unwrap();
        for (number, data) in &pictures {
            let shown = decoder.decode(data);
            let shown = shown.unwrap_or_else(|e| panic!("{}, {number}: {e}", path.display()));
            let shown = shown.unwrap().to_memory().unwrap();
            assert_eq!(read(&shown), Some(*number), "{}", path.display());
        }
        // What does not begin, what is missing and what is broken is refused, or
        // shown as far as it goes; it goes on with one that stands alone.
        let mut decoder = made().unwrap();
        assert!(decoder.decode(pictures[1].1).is_err());
        decoder.decode(pictures[0].1).unwrap();
        let missing = decoder.decode(pictures[3].1);
        // macOS shows what it can.
        assert!(missing.is_err() || cfg!(target_os = "macos"));
        let half = &pictures[1].1[..pictures[1].1.len() / 2];
        let _ = decoder.decode(half);
        let _ = decoder.decode(b"\0\0\0\x01\x65 not a picture");
        for (number, data) in &pictures[8..] {
            let shown = decoder.decode(data).unwrap().unwrap().to_memory().unwrap();
            assert_eq!(read(&shown), Some(*number));
        }
        eprintln!("{} is read", path.display());
    }
}

/// Not a test but how `tests/h264` got what this adapter makes of the pattern,
/// see `codecs.rs`.
#[test]
#[ignore = "writes a stream for the other tests"]
fn write_the_stream_of_this_adapter() {
    const SIZE: (u32, u32) = (322, 182);
    let settings = Settings {
        width: SIZE.0,
        height: SIZE.1,
        bits_per_second: 1_500_000,
        frames_per_second: 60,
    };
    let mut encoder = encoder(settings, None, false, &[]).unwrap();
    let mut pattern = Pattern::new(SIZE.0, SIZE.1);
    let mut stream = Vec::new();
    for i in 0..12 {
        let picture = next(&mut pattern);
        let number = read(&picture.pixels.to_memory().unwrap()).unwrap();
        let packet = encoder.encode(&picture, i == 0 || i == 8).unwrap();
        stream.extend(number.to_le_bytes());
        stream.extend(u32::try_from(packet.data.len()).unwrap().to_le_bytes());
        stream.extend(packet.data);
    }
    fs::write(env::var_os("OUTPOST_TEST_WRITE").unwrap(), stream).unwrap();
}

/// As in a session whose line is busy.
#[test]
fn the_rate_may_change_all_the_time() {
    let settings = Settings {
        width: 1280,
        height: 720,
        bits_per_second: 8_000_000,
        frames_per_second: 60,
    };
    let Ok(mut encoder) = encoder(settings, None, false, &[]) else {
        assert!(!is_expected(), "there is an adapter, and no encoder");
        return;
    };
    // Its driver goes wrong at the second change, down to crashing. It is
    // only there in Windows' Linux, which has no desktop to show.
    if encoder.name().contains("D3D12 (Intel") {
        eprintln!("skipped: {}", encoder.name());
        return;
    }
    let mut pattern = Pattern::new(1280, 720);
    for i in 0..300 {
        if i % 15 == 14 {
            encoder.set_rate(2_000_000 + i * 30_000, 60 - i % 30);
        }
        encoder.encode(&next(&mut pattern), i == 0).unwrap();
    }
}
