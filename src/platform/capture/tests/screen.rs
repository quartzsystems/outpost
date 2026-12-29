// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The screen of the machine the tests run on. Nothing of it is kept.

#![cfg(windows)]
#![allow(clippy::unwrap_used)]

use std::time::{Duration, Instant};

use capture::{Picture, Source};

fn first(source: &mut dyn Source) -> Picture {
    let began = Instant::now();
    while began.elapsed() < Duration::from_secs(5) {
        let change = source.next(Duration::from_millis(100)).unwrap();
        if let Some(picture) = change.picture {
            return picture;
        }
    }
    panic!("no picture within 5 seconds");
}

#[test]
fn the_primary_display_is_captured_both_ways() {
    capture::prepare();
    let displays = capture::displays().unwrap();
    let primary = displays.iter().find(|d| d.primary).unwrap();
    assert_eq!((primary.x, primary.y), (0, 0));
    assert_eq!(
        capture::displays().unwrap(),
        displays,
        "the same every time"
    );
    for d in &displays {
        assert!(d.id != 0 && displays.iter().filter(|o| o.id == d.id).count() == 1);
    }
    for mut source in [
        capture::open(0).unwrap(),
        capture::open_plain(primary).unwrap(),
    ] {
        assert_eq!(source.size(), (primary.width, primary.height));
        let picture = first(&mut *source);
        let bitmap = picture.pixels.to_memory().unwrap();
        assert_eq!((bitmap.width, bitmap.height), source.size());
        println!("{}: {} x {}", source.name(), bitmap.width, bitmap.height);
    }
}

/// As many as this machine has, each on a thread of its own like in a session.
#[test]
fn all_displays_are_captured_at_once() {
    capture::prepare();
    let displays = capture::displays().unwrap();
    std::thread::scope(|threads| {
        for display in &displays {
            threads.spawn(move || {
                let mut source = capture::open(display.id).unwrap();
                assert_eq!(source.size(), (display.width, display.height));
                let bitmap = first(&mut *source).pixels.to_memory().unwrap();
                assert_eq!((bitmap.width, bitmap.height), source.size());
                println!(
                    "{} at {}, {}: {}",
                    display.name,
                    display.x,
                    display.y,
                    source.name()
                );
            });
        }
    });
}
