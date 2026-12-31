// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What a Mac plays is heard, by itself: only where `OUTPOST_TEST_INPUT` says
//! that nobody works there, and where the system allows it.

#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, clippy::print_stderr)]

use std::{
    f32::consts::TAU,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use sound::{PIECE, Piece, Player, Queue};

#[test]
fn what_is_played_is_heard() {
    if std::env::var_os("OUTPOST_TEST_INPUT").is_none() {
        eprintln!("skipped: OUTPOST_TEST_INPUT is not set");
        return;
    }
    let queue = Arc::new(Mutex::new(Queue::default()));
    let player = match Player::open(queue.clone()) {
        Ok(player) => player,
        Err(e) => {
            eprintln!("skipped: {e}");
            return;
        }
    };
    if let Err(e) = sound::can_listen() {
        eprintln!("skipped: {e}");
        assert!(sound::listen().is_err());
        return;
    }
    let mut source = sound::listen().unwrap();
    let tone: Vec<i16> = (0..PIECE)
        .map(|i| (((i / 2 % 48) as f32 / 48.0 * TAU).sin() * 8000.0) as i16)
        .collect();
    let began = Instant::now();
    let mut heard = 0;
    while heard < 10 {
        assert!(
            began.elapsed() < Duration::from_secs(10),
            "nothing is heard"
        );
        let piece = Piece {
            captured_us: 0,
            samples: tone.clone(),
        };
        queue.lock().unwrap().push(piece, false);
        let piece = source.next(Duration::from_millis(20)).unwrap();
        heard += u32::from(piece.is_some_and(|p| !p.is_silent()));
    }
    drop(player);
}
