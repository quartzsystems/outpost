// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Whole remote desktop sessions with a real desktop of Linux at the device:
//! its screen, mouse, keyboard, clipboard and sound, with other people's
//! programs on it. The viewer has no window here; `remote_window` has that.
//!
//! It takes the desktop it runs on, so it only does anything where
//! `OUTPOST_TEST_INPUT` is set, as `ci/desktop.sh` does for one of its own.

#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::print_stderr)]

mod common;
#[path = "common/remote.rs"]
mod remote_bed;

use std::{
    collections::BTreeMap,
    fs,
    io::Write as _,
    path::Path,
    process::{Child, Command as Program, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

use client::{Command, Event, Files, Going, headless};
use input::Recorder;
use outpost_remote_agent::Screen;
use remote_bed::{LIMIT, Real};
use sqlx::PgPool;
use tokio::{sync::mpsc, time::Instant};
use video::{Decoder as _, tiles::TileDecoder};
use wire::remote::{
    Abilities, Can, Codec, KeyChanged, PointerButton, PointerMoved, SetSwitch, Switch, TypeText,
    pointer_button::Button,
};

const BACKGROUND: &str = "#3264c8";
const BLUE: [u8; 3] = [0xc8, 0x64, 0x32];
/// Where its terminal is, away from its border and its text.
const IN_IT: (u32, u32) = (300, 200);

/// What somebody at the device has open. It ends with the test.
struct Open(Child);

impl Open {
    fn new(program: &str, arguments: &[&str]) -> Self {
        let mut program = Program::new(program);
        Self(
            program
                .args(arguments)
                .env("LC_ALL", "C.UTF-8")
                .spawn()
                .unwrap(),
        )
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[derive(Default)]
struct Seen {
    screen: Option<TileDecoder>,
    /// The color where the terminal is.
    there: [u8; 3],
    codec: Option<Codec>,
    abilities: Abilities,
    on: Vec<Switch>,
    copied: Vec<String>,
    loud: usize,
    transfers: BTreeMap<u64, Going>,
}

struct Viewer {
    say: mpsc::UnboundedSender<Command>,
    seen: Arc<Mutex<Seen>>,
    runs: tokio::task::JoinHandle<headless::Report>,
}

fn sees(seen: &mut Seen, event: &Event) {
    match event {
        Event::Stream(s) => {
            seen.codec = Some(s.codec());
            seen.screen = Some(TileDecoder::new(s.width, s.height).unwrap());
        }
        Event::Picture(p) => {
            let screen = seen.screen.as_mut().unwrap();
            if let Some(picture) = screen.decode(&p.frame.data).unwrap() {
                let bitmap = picture.to_memory().unwrap();
                let at = (IN_IT.1 * bitmap.width + IN_IT.0) as usize * 4;
                seen.there = bitmap.data[at..at + 3].try_into().unwrap();
            }
        }
        Event::Abilities(a) => seen.abilities = a.clone(),
        Event::Switches(all) => {
            seen.on = all.iter().filter(|s| s.on).map(|s| s.switch()).collect();
        }
        Event::Copied(text) => seen.copied.push(text.clone()),
        Event::Sound(part) => seen.loud += usize::from(part.data.len() > 20),
        Event::Transfer(t) => {
            seen.transfers.insert(t.id, t.state.clone());
        }
        _ => {}
    }
}

impl Viewer {
    fn new(options: client::Options) -> Self {
        let (say, commands) = mpsc::unbounded_channel();
        let seen = Arc::<Mutex<Seen>>::default();
        let (theirs, looks) = (say.clone(), seen.clone());
        let runs = tokio::spawn(async move {
            let look = |e: &Event| sees(&mut looks.lock().unwrap(), e);
            headless::view_with(options, u64::MAX, 3 * LIMIT, theirs, commands, look).await
        });
        Self { say, seen, runs }
    }

    async fn until(&self, what: &str, is: impl Fn(&Seen) -> bool) -> Duration {
        let since = Instant::now();
        while !is(&self.seen.lock().unwrap()) {
            assert!(since.elapsed() < LIMIT, "not {what}");
            assert!(!self.runs.is_finished(), "it is over, and not {what}");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        since.elapsed()
    }

    fn says(&self, message: impl Into<wire::remote::ViewerMessage>) {
        self.say.send(Command::Say(message.into())).unwrap();
    }

    fn key(&self, scan_code: u32) {
        for down in [true, false] {
            self.says(KeyChanged {
                display: 1,
                scan_code,
                down,
                ..KeyChanged::default()
            });
        }
    }

    fn clicks(&self, (x, y): (u32, u32)) {
        self.says(PointerMoved {
            display: 1,
            x,
            y,
            tag: None,
        });
        for down in [true, false] {
            self.says(PointerButton {
                display: 1,
                button: Button::Left.into(),
                down,
                x,
                y,
                tag: None,
            });
        }
    }

    async fn ends(self) -> headless::Report {
        self.say.send(Command::End("done".into())).unwrap();
        self.runs.await.unwrap()
    }
}

async fn holds(file: &Path, wanted: &str) {
    let since = Instant::now();
    loop {
        let is = fs::read(file).unwrap_or_default();
        let is = String::from_utf8_lossy(&is);
        if is == wanted {
            return;
        }
        assert!(since.elapsed() < LIMIT, "{is:?}, not {wanted:?}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// What a program at the device pastes.
fn pasted() -> String {
    let out = Program::new("xclip")
        .args(["-selection", "clipboard", "-out"])
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap()
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn somebody_works_at_a_desktop_of_linux(pool: PgPool) {
    if std::env::var_os("OUTPOST_TEST_INPUT").is_none() {
        eprintln!("skipped: OUTPOST_TEST_INPUT is not set");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let typed = dir.path().join("typed");
    let real = Real::with(pool, Screen::new(), Recorder::default()).await;
    real.stage.has_files_in(dir.path());
    let viewer = Viewer::new(real.start(&real.bed.server).await);
    let first = viewer.until("shown", |s| s.codec.is_some()).await;
    // No encoder of H.264 without a graphics adapter: our own codec.
    let codec = viewer.seen.lock().unwrap().codec;
    assert_eq!(codec, Some(Codec::Tiles));

    let save = format!("cat > '{}'", typed.display());
    let terminal = Open::new(
        "xterm",
        &[
            "-geometry",
            "90x30+0+0",
            "-bg",
            BACKGROUND,
            "-fg",
            BACKGROUND,
            "-cr",
            BACKGROUND,
            "-u8",
            "-e",
            "sh",
            "-c",
            &save,
        ],
    );
    let shown = viewer.until("blue", |s| s.there == BLUE).await;
    eprintln!("joined after {first:?}, a terminal seen after {shown:?}");

    // By keys, and as text whatever the keyboard has.
    viewer.clicks(IN_IT);
    for key in [0x23, 0x12, 0x26, 0x26, 0x18, 0x1c] {
        viewer.key(key);
    }
    holds(&typed, "hello\n").await;
    let text = "Größe: 5 €, \"ß\" {日本}\n".to_owned();
    let all = format!("hello\n{text}");
    viewer.says(TypeText { text });
    holds(&typed, &all).await;

    // Both ways.
    viewer
        .say
        .send(Command::Copy("from the viewer".into()))
        .unwrap();
    let since = Instant::now();
    while pasted() != "from the viewer" {
        assert!(since.elapsed() < LIMIT, "it is not on the clipboard");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let mut copy = Program::new("xclip")
        .args(["-selection", "clipboard", "-in"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut to = copy.stdin.take().unwrap();
    to.write_all(b"from the device").unwrap();
    drop(to);
    copy.wait().unwrap();
    viewer
        .until("copied", |s| s.copied == ["from the device"])
        .await;

    // A tone that is nobody's: the sound server here plays to none.
    viewer.says(SetSwitch {
        switch: Switch::Sound.into(),
        on: true,
    });
    let tone = dir.path().join("tone");
    let wave = (0..96_000u32).flat_map(|i| {
        let at = f64::from(i / 2) * 440.0 * std::f64::consts::TAU / 48_000.0;
        #[allow(clippy::cast_possible_truncation)]
        let level = (at.sin() * 12_000.0) as i16;
        level.to_le_bytes()
    });
    fs::write(&tone, wave.collect::<Vec<u8>>()).unwrap();
    viewer
        .until("listened to", |s| s.on.contains(&Switch::Sound))
        .await;
    let tone = tone.to_str().unwrap();
    let plays = Open::new(
        "pacat",
        &[
            "--playback",
            "--rate=48000",
            "--channels=2",
            "--format=s16le",
            tone,
        ],
    );
    viewer.until("heard", |s| s.loud > 20).await;
    drop(plays);

    // A file, there and back.
    let (mine, theirs) = (dir.path().join("viewer"), dir.path().join("device"));
    for folder in [&mine, &theirs, &dir.path().join("back")] {
        fs::create_dir(folder).unwrap();
    }
    fs::write(mine.join("a.bin"), vec![7; 3_000_000]).unwrap();
    let there = theirs.to_str().unwrap().to_owned();
    let send = Files::Send(vec![mine.join("a.bin")], there.clone());
    viewer.say.send(Command::Files(send)).unwrap();
    let done = |count: usize| {
        move |s: &Seen| {
            s.transfers.len() == count && s.transfers.values().all(|t| *t == Going::Done)
        }
    };
    viewer.until("sent", done(1)).await;
    let back = Files::Receive(vec![format!("{there}/a.bin")], dir.path().join("back"));
    viewer.say.send(Command::Files(back)).unwrap();
    viewer.until("received", done(2)).await;
    assert_eq!(
        fs::read(dir.path().join("back/a.bin")).unwrap(),
        vec![7; 3_000_000]
    );

    // The device's own mouse and keyboard, while ours go on.
    viewer.says(SetSwitch {
        switch: Switch::BlockInput.into(),
        on: true,
    });
    viewer
        .until("blocked", |s| s.on.contains(&Switch::BlockInput))
        .await;
    viewer.key(0x1e);
    viewer.key(0x1c);
    holds(&typed, &format!("{all}a\n")).await;

    drop(terminal);
    let gone = viewer.until("gone", |s| s.there != BLUE).await;
    eprintln!("seen to be closed after {gone:?}");
    let abilities = viewer.seen.lock().unwrap().abilities.clone();
    let report = viewer.ends().await;
    eprintln!("{report}");
    assert_eq!(report.lost, 0);
    assert_eq!(real.reason().await, "done");

    // All that the viewer has can be done, or it says why not.
    for can in (1..).map_while(|i| Can::try_from(i).ok()) {
        let said = abilities.list.iter().find(|a| a.can() == can);
        let said = said.unwrap_or_else(|| panic!("nothing is said of {can:?}"));
        eprintln!("{can:?}: {}", said.unavailable);
    }
    let cannot = |can: Can| {
        let mut all = abilities.list.iter();
        all.any(|a| a.can() == can && !a.unavailable.is_empty())
    };
    assert!(cannot(Can::H264) && cannot(Can::BlankScreens));
    assert!(!cannot(Can::Control) && !cannot(Can::Sound) && !cannot(Can::BlockInput));
}
