// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The viewer's own program in its own window, used as people use it: with a
//! mouse and a keyboard. The device writes down what reaches it. Both ends are
//! on one computer here, where a text field could not have the focus beside
//! the viewer; that the device types into one is tested by itself, in
//! `platform/input`.
//!
//! It takes the mouse and the keyboard of the machine it runs on, so it only
//! does anything where `OUTPOST_TEST_INPUT` is set, on CI's runners, with the
//! viewer's program in `OUTPOST_VIEWER`.

#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::print_stderr)]

mod common;
#[path = "common/remote.rs"]
mod remote_bed;

use std::time::Duration;

use input::{Act, Button, Input};
use remote_bed::{Line, Real};
use sqlx::PgPool;
use tokio::time::{Instant, sleep};
use window::Found;

const LIMIT: Duration = Duration::from_secs(20);
const SOON: Duration = Duration::from_secs(3);
const A: u16 = 0x1e;

fn viewer() -> Option<String> {
    let program = std::env::var("OUTPOST_VIEWER").ok();
    let found = program.filter(|_| std::env::var_os("OUTPOST_TEST_INPUT").is_some());
    if found.is_none() {
        eprintln!("skipped: OUTPOST_TEST_INPUT and OUTPOST_VIEWER are not set");
    }
    found
}

/// Somebody in front of the viewer.
struct Person {
    hands: Box<dyn Input + Send>,
    real: Real,
    line: Line,
    viewer: tokio::process::Child,
}

impl Person {
    async fn opens(pool: PgPool, program: &str, displays: &[(u32, u32)], more: &[&str]) -> Self {
        let (real, _) = Real::with_displays(pool, displays).await;
        let line = Line::to(&real.bed.server).await;
        let ticket = real.start(&line.address).await.ticket;
        let server = line.address.replacen("http://", "", 1);
        let viewer = tokio::process::Command::new(program)
            .arg(format!("outpost://session?server={server}&ticket={ticket}"))
            .args(more)
            .env("OUTPOST_LOG", "error,window=debug,outpost_viewer=debug")
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        Self {
            hands: input::by_hand(),
            real,
            line,
            viewer,
        }
    }

    /// Its windows, once there are so many with a picture.
    async fn windows(&self, count: usize) -> Vec<Found> {
        let until = Instant::now() + LIMIT;
        loop {
            let all = window::windows_of(self.viewer.id().unwrap());
            let shown = all.iter().filter(|w| w.title.contains(" – ")).cloned();
            let shown: Vec<Found> = shown.collect();
            if shown.len() == count {
                return shown;
            }
            assert!(Instant::now() < until, "{all:?}");
            sleep(Duration::from_millis(100)).await;
        }
    }

    async fn acts(&mut self, act: Act) {
        self.hands.act(act).unwrap();
        sleep(Duration::from_millis(30)).await;
    }

    async fn clicks(&mut self, x: i32, y: i32) {
        self.acts(Act::Move { x, y }).await;
        for down in [true, false] {
            let button = Button::Left;
            self.acts(Act::Button { button, down }).await;
        }
    }

    async fn clicks_picture(&mut self, window: &Found) {
        let (x, y) = (window.width / 2, window.height * 3 / 4);
        self.clicks(window.x + x, window.y + y).await;
    }

    async fn key(&mut self, code: u16, down: bool) {
        let extended = false;
        self.acts(Act::Key {
            code,
            extended,
            down,
        })
        .await;
    }

    /// Types a letter; whether the device was given it within this time.
    async fn types(&mut self, within: Duration) -> bool {
        let pressed = |real: &Real, down| {
            let key = Act::Key {
                code: A,
                extended: false,
                down,
            };
            real.input.acts().contains(&key)
        };
        self.real.input.acts().clear();
        self.key(A, true).await;
        self.key(A, false).await;
        let until = Instant::now() + within;
        while Instant::now() < until {
            if pressed(&self.real, true) && pressed(&self.real, false) {
                return true;
            }
            sleep(Duration::from_millis(20)).await;
        }
        false
    }

    /// The same, for whoever tries again until it works.
    async fn types_at_last(&mut self) -> bool {
        let until = Instant::now() + LIMIT;
        while Instant::now() < until {
            if self.types(Duration::from_millis(500)).await {
                return true;
            }
        }
        false
    }

    /// Before the first: the picture has to be there.
    async fn begins(&mut self, window: &Found) {
        let until = Instant::now() + LIMIT;
        loop {
            self.clicks_picture(window).await;
            if self.types(Duration::from_millis(500)).await {
                return;
            }
            let front = window::in_front();
            assert!(
                Instant::now() < until,
                "no key arrives; in front: {front:?}"
            );
        }
    }
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn what_is_typed_in_the_window_reaches_the_device(pool: PgPool) {
    let Some(program) = viewer() else { return };
    let sizes = [(640, 360), (640, 360)];
    let mut person = Person::opens(pool, &program, &sizes, &["--pop-out"]).await;
    let windows = person.windows(2).await;
    let is_popped = |w: &&Found| w.title.contains("Monitor");
    let popped = windows.iter().find(is_popped).cloned().unwrap();
    let main = windows.iter().find(|w| !is_popped(w)).cloned().unwrap();
    person.begins(&main).await;

    // A panel is opened, and closed by a click on the picture.
    person
        .clicks(main.x + main.width / 2 - 115, main.y + 20)
        .await;
    assert!(person.types(SOON).await, "with a panel open");
    person.clicks_picture(&main).await;
    assert!(person.types(SOON).await, "after a panel was closed");

    person.clicks_picture(&popped).await;
    assert!(person.types(SOON).await, "in a monitor's own window");
    person.clicks_picture(&main).await;
    assert!(person.types(SOON).await, "back in the first one");

    // Nobody clicks anything after that.
    person.line.cut();
    assert!(person.types_at_last().await, "after a lost connection");

    // Ctrl+Alt+Shift+Q, and what is typed is this computer's.
    let chord = [0x1d, 0x38, 0x2a, 0x10];
    for code in chord {
        person.key(code, true).await;
    }
    for code in chord.into_iter().rev() {
        person.key(code, false).await;
    }
    assert!(!person.types(Duration::from_secs(1)).await, "it was freed");
    person.clicks_picture(&main).await;
    assert!(person.types(SOON).await, "a click takes it again");
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn what_is_typed_in_full_screen_reaches_the_device(pool: PgPool) {
    let Some(program) = viewer() else { return };
    let mut person = Person::opens(pool, &program, &[(640, 360)], &["--full-screen"]).await;
    let window = person.windows(1).await.remove(0);
    person.begins(&window).await;
    let window = person.windows(1).await.remove(0);
    assert_eq!(
        (window.x, window.y),
        (0, 0),
        "it is full screen: {window:?}"
    );
}
