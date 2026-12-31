// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The helper as the program it is on a device, on a desktop of its own: what
//! it did is undone when it ends, and when it is killed. Only where
//! `OUTPOST_TEST_INPUT` is set, as `ci/desktop.sh` does.

#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::print_stderr)]

use std::{
    io::{Read, Write},
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

use wire::{
    Message,
    remote::{
        Abilities, Can, DeviceMessage, KeyChanged, SetSwitch, StartStream, Switch, ViewerMessage,
        device_message::Body,
    },
};
use x11rb::{
    connection::Connection as _,
    protocol::{
        screensaver::ConnectionExt as _,
        xproto::{Blanking, ConnectionExt as _, Exposures, ScreenSaver},
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

const WITHIN: Duration = Duration::from_secs(5);
const HELPER: &str = env!("CARGO_BIN_EXE_outpost-remote-agent");

struct Helper {
    child: Child,
    said: mpsc::Receiver<DeviceMessage>,
}

impl Helper {
    fn new() -> Self {
        let mut child = Command::new(HELPER)
            .args(["helper", "0", "0"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut from = child.stdout.take().unwrap();
        let (say, said) = mpsc::channel();
        std::thread::spawn(move || {
            let mut size = [0; 4];
            while from.read_exact(&mut size).is_ok() {
                let mut bytes = vec![0; u32::from_be_bytes(size) as usize];
                if from.read_exact(&mut bytes).is_err() {
                    break;
                }
                let _ = say.send(DeviceMessage::decode(&bytes[..]).unwrap());
            }
        });
        Self { child, said }
    }

    fn is_told(&mut self, message: impl Into<ViewerMessage>) {
        let bytes = message.into().encode_to_vec();
        let to = self.child.stdin.as_mut().unwrap();
        let size = u32::try_from(bytes.len()).unwrap();
        to.write_all(&size.to_be_bytes()).unwrap();
        to.write_all(&bytes).unwrap();
        to.flush().unwrap();
    }

    fn turns_on(&mut self, switch: Switch) {
        self.is_told(SetSwitch {
            switch: switch.into(),
            on: true,
        });
        let until = Instant::now() + WITHIN;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            let said = self.said.recv_timeout(left).unwrap();
            if let Some(Body::Switches(all)) = said.body
                && let Some(state) = all.states.iter().find(|s| s.switch() == switch)
            {
                assert_eq!((&*state.unavailable, &*state.ended), ("", ""), "{switch:?}");
                if state.on {
                    return;
                }
            }
        }
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn waits_for(what: &str, is: impl Fn() -> bool) {
    let until = Instant::now() + WITHIN;
    while !is() {
        assert!(Instant::now() < until, "not {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Whether some device of the server's is held by one program.
fn is_blocked() -> bool {
    // Who tries to block them is refused while another does.
    input::by_hand().block(true).is_err()
}

fn a_is_down(server: &RustConnection) -> bool {
    // An A of a PC's keyboard, as an X server counts keys.
    const A: usize = 0x1e + 8;
    let keys = server.query_keymap().unwrap().reply().unwrap().keys;
    keys[A / 8] & 1 << (A % 8) != 0
}

#[test]
fn what_it_did_is_undone_when_it_is_gone() {
    if std::env::var_os("OUTPOST_TEST_INPUT").is_none() {
        eprintln!("skipped: OUTPOST_TEST_INPUT is not set");
        return;
    }
    let (server, screen) = x11rb::connect(None).unwrap();
    let root = server.setup().roots[screen].root;
    let before = server.get_screen_saver().unwrap().reply().unwrap();
    server
        .set_screen_saver(1, 0, Blanking::PREFERRED, Exposures::DEFAULT)
        .unwrap();
    server.sync().unwrap();
    let is_off = || {
        let about = server.screensaver_query_info(root).unwrap();
        about.reply().unwrap().state == 1
    };
    for killed in [false, true] {
        let mut helper = Helper::new();
        // Nobody is told anything before there is a viewer.
        helper.is_told(StartStream::default());
        helper.turns_on(Switch::BlockInput);
        helper.turns_on(Switch::StayAwake);
        helper.is_told(KeyChanged {
            display: 1,
            scan_code: 0x1e,
            down: true,
            ..KeyChanged::default()
        });
        waits_for("pressed", || a_is_down(&server));
        assert!(is_blocked());
        std::thread::sleep(Duration::from_millis(1500));
        assert!(!is_off(), "the screen went off");

        let began = Instant::now();
        if killed {
            helper.child.kill().unwrap();
        } else {
            // As when the service is gone.
            drop(helper.child.stdin.take());
        }
        helper.child.wait().unwrap();
        // The service starts another at once: that one lets go of the keys.
        let next = killed.then(Helper::new);
        waits_for("free again", || !is_blocked());
        waits_for("let go", || !a_is_down(&server));
        waits_for("off", is_off);
        drop(next);
        eprintln!("undone after {:?}, killed: {killed}", began.elapsed());
        server.force_screen_saver(ScreenSaver::RESET).unwrap();
        server.sync().unwrap();
    }
    server
        .set_screen_saver(
            before.timeout.cast_signed(),
            0,
            Blanking::PREFERRED,
            Exposures::DEFAULT,
        )
        .unwrap();
    server.sync().unwrap();
}

#[test]
fn it_says_all_that_it_can_do_and_why_not() {
    if std::env::var_os("OUTPOST_TEST_INPUT").is_none() {
        eprintln!("skipped: OUTPOST_TEST_INPUT is not set");
        return;
    }
    let asked = Command::new(HELPER).args(["helper", "abilities"]).output();
    let asked = asked.unwrap();
    assert!(asked.status.success());
    let said = Abilities::decode(&asked.stdout[..]).unwrap().list;
    let why = |can: Can| {
        let one = said.iter().find(|a| a.can() == can);
        one.map(|a| a.unavailable.clone())
    };
    assert_eq!(why(Can::Control).as_deref(), Some(""));
    assert!(why(Can::BlankScreens).is_some_and(|w| w.ends_with('.')));
    // Without a display there is nothing to say.
    let nowhere = Command::new(HELPER)
        .args(["helper", "abilities"])
        .env_remove("DISPLAY")
        .status();
    assert!(!nowhere.unwrap().success());
}
