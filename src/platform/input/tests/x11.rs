// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The clipboard of an X server, with other programs beside: only where
//! `OUTPOST_TEST_INPUT` says that nobody's own is taken, as on CI's runners.

#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used)]

use std::{
    io::Write,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

use input::clipboard::{Clipboard, Copied, MOST, Put, open};

const WITHIN: Duration = Duration::from_secs(5);

fn is_allowed() -> bool {
    let is = std::env::var_os("OUTPOST_TEST_INPUT").is_some();
    if !is {
        eprintln!("skipped: OUTPOST_TEST_INPUT is not set");
    }
    is
}

fn listens() -> (Box<dyn Clipboard>, Receiver<Copied>) {
    let (say, said) = mpsc::channel();
    let hear = Box::new(move |c| {
        let _ = say.send(c);
    });
    (open(hear).unwrap(), said)
}

/// Another program copies this.
fn copies(form: &str, data: &[u8]) {
    let mut xclip = Command::new("xclip")
        .args(["-selection", "clipboard", "-in", "-t", form])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    xclip.stdin.take().unwrap().write_all(data).unwrap();
    assert!(xclip.wait().unwrap().success());
}

/// Another program pastes.
fn pastes(form: &str) -> Vec<u8> {
    let xclip = Command::new("xclip")
        .args(["-selection", "clipboard", "-out", "-t", form])
        .output();
    xclip.unwrap().stdout
}

fn silent(said: &Receiver<Copied>) -> bool {
    said.recv_timeout(Duration::from_millis(300)).is_err()
}

fn waits_for(what: impl Fn() -> bool) {
    let until = Instant::now() + WITHIN;
    while !what() {
        assert!(Instant::now() < until, "it does not come");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// One test, as there is one clipboard.
#[test]
fn what_is_copied_goes_both_ways() {
    if !is_allowed() {
        return;
    }
    copies("UTF8_STRING", b"from before");
    let (one, theirs) = listens();
    let (other, ours) = listens();
    assert!(silent(&ours) && silent(&theirs));
    assert_eq!(
        one.read().unwrap(),
        Some(Copied::Text("from before".into()))
    );
    // Each hears the other, and not itself; and lines end as they do here.
    one.put(Put::Text("one\r\n€😀".into()));
    let text = |text: &str| Copied::Text(text.into());
    assert_eq!(ours.recv_timeout(WITHIN).unwrap(), text("one\n€😀"));
    other.put(Put::Text("two".into()));
    assert_eq!(theirs.recv_timeout(WITHIN).unwrap(), text("two"));
    // The same again changes nothing: it would go around forever.
    one.put(Put::Text("two".into()));
    assert!(silent(&ours) && silent(&theirs));
    // Other programs get it, and what they copy is heard.
    assert_eq!(pastes("UTF8_STRING"), b"two");
    copies("UTF8_STRING", "drei ü".as_bytes());
    assert_eq!(ours.recv_timeout(WITHIN).unwrap(), text("drei ü"));
    assert_eq!(theirs.recv_timeout(WITHIN).unwrap(), text("drei ü"));
    // Pictures as they are, larger than goes in one piece, both ways.
    let picture: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
    one.put(Put::Picture(picture.clone()));
    assert_eq!(
        ours.recv_timeout(WITHIN).unwrap(),
        Copied::Picture(picture.clone())
    );
    waits_for(|| pastes("image/png") == picture);
    // That program gives something this large to one at a time.
    drop(one);
    copies("image/png", &picture[1..]);
    assert_eq!(
        ours.recv_timeout(WITHIN).unwrap(),
        Copied::Picture(picture[1..].to_vec())
    );
    // More text than is passed on.
    copies("UTF8_STRING", &vec![b'a'; MOST + 1]);
    assert_eq!(ours.recv_timeout(WITHIN).unwrap(), Copied::TooLarge);
}
