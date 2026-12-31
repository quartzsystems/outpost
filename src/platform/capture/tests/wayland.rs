// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Sharing something of a Wayland desktop, which has somebody choose it. Set
//! `OUTPOST_TEST_WAYLAND_SHARE` to a command that does.

#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{
    env,
    process::Command,
    thread,
    time::{Duration, Instant},
};

use capture::{Share, Shared};

#[test]
fn what_somebody_chooses_is_shown() {
    let Ok(choose) = env::var("OUTPOST_TEST_WAYLAND_SHARE") else {
        println!("skipped: OUTPOST_TEST_WAYLAND_SHARE is not set");
        return;
    };
    assert_eq!(capture::cannot_share(), None);
    let offers = capture::offers().unwrap();
    assert_eq!(offers.len(), 1);
    assert_eq!(offers[0].what, Shared::Asked);
    let chooses = thread::spawn(move || {
        thread::sleep(Duration::from_secs(2));
        let done = Command::new("sh").args(["-c", &choose]).status().unwrap();
        assert!(done.success());
    });
    let share = Share::begin(Shared::Asked).unwrap();
    chooses.join().unwrap();
    // Twice: a sender begins again when its connection does.
    for _ in 0..2 {
        let mut source = share.open().unwrap();
        let (width, height) = source.size();
        assert!(width.is_multiple_of(2) && height.is_multiple_of(2));
        let since = Instant::now();
        let picture = loop {
            assert!(since.elapsed() < Duration::from_secs(5), "no picture");
            let change = source.next(Duration::from_millis(100)).unwrap();
            if let Some(picture) = change.picture {
                break picture.pixels.to_memory().unwrap();
            }
        };
        assert_eq!((picture.width, picture.height), (width, height));
        let first = &picture.data[..3];
        let more = picture.data.as_chunks::<4>().0;
        assert!(more.iter().any(|p| &p[..3] != first), "it is of one color");
    }
}
