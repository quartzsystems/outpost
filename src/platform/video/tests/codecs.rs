// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What goes through this system's own codecs comes out as it was, picture by
//! picture. The hardware ones are tried where there are any.

#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::print_stderr)]

use std::time::{Duration, Instant};

use capture::{
    Bitmap, Device, Picture, Pixels, Source, Texture,
    pattern::{Pattern, read},
};
use video::{Codec, Encoder, Settings, decoder, encoder, encoders};

const PICTURES: u32 = 40;

/// How far two pictures are apart in brightness, on average. Four pixels share
/// a color, which the pattern has too many of to compare them here.
fn apart(a: &Bitmap, b: &Bitmap) -> f64 {
    let light = |p: &[u8; 4]| {
        let [b, g, r, _] = p.map(f64::from);
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };
    let pairs = a
        .data
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.data.as_chunks::<4>().0);
    let sum: f64 = pairs.map(|(a, b)| (light(a) - light(b)).abs()).sum();
    sum / f64::from(a.width * a.height)
}

fn settings(width: u32, height: u32) -> Settings {
    Settings {
        width,
        height,
        bits_per_second: 12_000_000,
        frames_per_second: 60,
    }
}

/// Encodes and decodes the test pattern, and checks each picture's number.
fn round_trip(
    mut encoder: Box<dyn Encoder>,
    (width, height): (u32, u32),
    from: Option<&Device>,
    to: Option<&Device>,
) {
    let mut pattern = Pattern::new(width, height);
    let mut decoder = decoder(Codec::H264, width, height, to, false).unwrap();
    let (mut encoding, mut decoding) = (Duration::ZERO, Duration::ZERO);
    let (mut bytes, mut keys, mut worst) = (0, Vec::new(), 0.0f64);
    for i in 0..PICTURES {
        let picture = loop {
            if let Some(picture) = pattern.next(Duration::from_millis(100)).unwrap().picture {
                break picture;
            }
        };
        let original = picture.pixels.to_memory().unwrap();
        let expected = read(&original).unwrap();
        let picture = match from {
            None => picture,
            Some(device) => Picture {
                pixels: Pixels::Texture(Texture {
                    texture: device.upload(&original).unwrap(),
                    device: device.clone(),
                    held: std::sync::Arc::default(),
                }),
                ..picture
            },
        };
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
        let pixels = decoder
            .decode(&packet.data)
            .unwrap()
            .unwrap_or_else(|| panic!("{}: picture {i} is held back", decoder.name()));
        decoding += began.elapsed();
        let bitmap = pixels.to_memory().unwrap();
        assert_eq!((bitmap.width, bitmap.height), (width, height));
        assert_eq!(read(&bitmap), Some(expected), "picture {i}");
        worst = worst.max(apart(&original, &bitmap));
    }
    eprintln!(
        "{} -> {} (hardware: {}), {width} x {height}: {:?} and {:?} a picture, {} bytes, {worst:.2} apart",
        encoder.name(),
        decoder.name(),
        decoder.hardware(),
        encoding / PICTURES,
        decoding / PICTURES,
        bytes / PICTURES as usize,
    );
    assert!(worst < 6.0, "the pictures are {worst} steps apart");
    assert_eq!(keys, [0, 20], "key frames only when asked for");
}

const SIZES: [(u32, u32); 3] = [(1920, 1080), (1366, 768), (641, 363)];

#[test]
fn software_encodes_pictures_from_memory() {
    for size in SIZES {
        let encoder = encoder(settings(size.0, size.1), None, true, &[]).unwrap();
        assert!(!encoder.hardware());
        round_trip(encoder, size, None, None);
    }
}

#[test]
fn every_hardware_encoder_works_or_says_that_it_does_not() {
    let Ok(device) = Device::new(None) else {
        eprintln!("this system has no graphics adapter");
        return;
    };
    let all = encoders();
    eprintln!("{all:?}");
    for (name, _) in all.iter().filter(|(_, hardware)| *hardware) {
        let others: Vec<String> = all
            .iter()
            .map(|(n, _)| n.clone())
            .filter(|n| n != name)
            .collect();
        for size in SIZES {
            for from in [None, Some(&device)] {
                match encoder(settings(size.0, size.1), from, false, &others) {
                    Ok(encoder) => round_trip(encoder, size, from, Some(&device)),
                    Err(e) => eprintln!("{name} at {size:?}: {e}"),
                }
            }
        }
    }
}

#[test]
fn software_encodes_pictures_on_the_adapter() {
    let Ok(device) = Device::new(None) else {
        eprintln!("this system has no graphics adapter");
        return;
    };
    let size = (1920, 1080);
    let encoder = encoder(settings(size.0, size.1), Some(&device), true, &[]).unwrap();
    round_trip(encoder, size, Some(&device), Some(&device));
}

#[test]
fn nonsense_is_refused_and_does_no_harm() {
    let mut decoder = decoder(Codec::H264, 640, 360, None, false).unwrap();
    for length in [0, 1, 5, 4000] {
        let _ = decoder.decode(&vec![0x5a; length]);
    }
}

/// Not a test but how `tests/h264` is made, for the systems without an encoder
/// of their own: what each of this computer's makes of the pattern.
#[test]
#[ignore = "writes the streams for other systems' tests"]
fn write_the_streams_for_other_systems() {
    const SIZE: (u32, u32) = (322, 182);
    for (name, hardware) in encoders() {
        let failed: Vec<String> = encoders()
            .into_iter()
            .map(|(other, _)| other)
            .filter(|other| *other != name)
            .collect();
        let settings = Settings {
            bits_per_second: 1_500_000,
            ..settings(SIZE.0, SIZE.1)
        };
        let Ok(mut encoder) = encoder(settings, None, !hardware, &failed) else {
            eprintln!("{name} cannot be had from memory");
            continue;
        };
        let mut pattern = Pattern::new(SIZE.0, SIZE.1);
        let mut stream = Vec::new();
        for i in 0..12 {
            let picture = loop {
                if let Some(picture) = pattern.next(Duration::from_millis(100)).unwrap().picture {
                    break picture;
                }
            };
            let number = read(&picture.pixels.to_memory().unwrap()).unwrap();
            let packet = encoder.encode(&picture, i == 0 || i == 8).unwrap();
            stream.extend(number.to_le_bytes());
            stream.extend(u32::try_from(packet.data.len()).unwrap().to_le_bytes());
            stream.extend(packet.data);
        }
        let file: String = name
            .to_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let to = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/h264");
        std::fs::create_dir_all(&to).unwrap();
        std::fs::write(to.join(format!("{file}.bin")), stream).unwrap();
    }
}
