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

use input::{Act, Button};
use wire::{
    Message,
    remote::{
        Abilities, Can, ClipboardPart, Codec, DeviceMessage, KeyChanged, PointerButton,
        PointerMoved, Present, Question, SetSwitch, StartStream, Switch, ToldAtDevice, TypeText,
        ViewerMessage, at_device_told::What, device_message::Body, pointer_button, told_at_device,
    },
};
use x11rb::{
    connection::Connection as _,
    protocol::{
        screensaver::ConnectionExt as _,
        xproto::{
            Blanking, ConnectionExt as _, CreateWindowAux, Exposures, MapState, ScreenSaver,
            WindowClass,
        },
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

const WITHIN: Duration = Duration::from_secs(5);
const HELPER: &str = env!("CARGO_BIN_EXE_outpost-remote-agent");

struct Helper {
    child: Child,
    said: mpsc::Receiver<DeviceMessage>,
    /// As it said last.
    able: Option<Abilities>,
}

impl Helper {
    fn new() -> Self {
        Self::with("")
    }

    /// At a Wayland desktop where this is remembered.
    fn with(token: &str) -> Self {
        let mut child = Command::new(HELPER)
            .args(["helper", "0", "0"])
            .env("OUTPOST_RESTORE_TOKEN", token)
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
        Self {
            child,
            said,
            able: None,
        }
    }

    fn is_told(&mut self, message: impl Into<ViewerMessage>) {
        let bytes = message.into().encode_to_vec();
        let to = self.child.stdin.as_mut().unwrap();
        let size = u32::try_from(bytes.len()).unwrap();
        to.write_all(&size.to_be_bytes()).unwrap();
        to.write_all(&bytes).unwrap();
        to.flush().unwrap();
    }

    /// Waits for it to say this.
    fn says<T>(
        &mut self,
        what: &str,
        within: Duration,
        mut is: impl FnMut(Body) -> Option<T>,
    ) -> T {
        let until = Instant::now() + within;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            let said = self.said.recv_timeout(left);
            let said = said.unwrap_or_else(|e| panic!("{what}: {e}"));
            if let Some(Body::Abilities(able)) = &said.body {
                self.able = Some(able.clone());
            }
            if let Some(found) = said.body.and_then(&mut is) {
                return found;
            }
        }
    }

    fn key(&mut self, code: u32, down: bool) {
        self.is_told(KeyChanged {
            scan_code: code,
            down,
            ..KeyChanged::default()
        });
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

/// The windows that no window manager has, from the lowest to the highest.
fn on_top(server: &RustConnection) -> Vec<u32> {
    let root = server.setup().roots[0].root;
    let all = server.query_tree(root).unwrap().reply().unwrap().children;
    let is_ours = |w: &u32| {
        let about = server.get_window_attributes(*w).unwrap().reply();
        about.is_ok_and(|a| a.override_redirect && a.map_state == MapState::VIEWABLE)
    };
    all.into_iter().filter(is_ours).collect()
}

/// `None` once it is gone.
fn size(server: &RustConnection, window: u32) -> Option<(u16, u16)> {
    let at = server.get_geometry(window).unwrap().reply().ok()?;
    Some((at.width, at.height))
}

/// The one window that was not there before, once it is.
fn appears(server: &RustConnection, before: &[u32]) -> u32 {
    let until = Instant::now() + WITHIN;
    loop {
        let new = on_top(server).into_iter().find(|w| !before.contains(w));
        if let Some(window) = new {
            return window;
        }
        assert!(Instant::now() < until, "nothing is shown");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Clicks along the lower edge of a window, from the right, until the helper
/// has said all of `wanted`.
fn clicks_until(helper: &mut Helper, server: &RustConnection, window: u32, wanted: &[What]) {
    let at = server.get_geometry(window).unwrap().reply().unwrap();
    let mut hand = input::by_hand();
    let mut said = Vec::new();
    let y = i32::from(at.y) + i32::from(at.height) - 30;
    for back in (10..i32::from(at.width)).step_by(20) {
        let x = i32::from(at.x) + i32::from(at.width) - back;
        hand.act(Act::Move { x, y }).unwrap();
        for down in [true, false] {
            let button = Button::Left;
            hand.act(Act::Button { button, down }).unwrap();
        }
        std::thread::sleep(Duration::from_millis(120));
        while let Ok(message) = helper.said.try_recv() {
            if let Some(Body::AtDeviceTold(told)) = message.body {
                said.extend(told.what);
            }
        }
        if wanted.iter().all(|w| said.contains(w)) {
            return;
        }
    }
    panic!("only {said:?} was said");
}

#[test]
fn whoever_is_there_is_asked_and_told() {
    if std::env::var_os("OUTPOST_TEST_INPUT").is_none() {
        eprintln!("skipped: OUTPOST_TEST_INPUT is not set");
        return;
    }
    let (server, _) = x11rb::connect(None).unwrap();
    let before = on_top(&server);
    let mut helper = Helper::new();
    let tells = |what| ToldAtDevice { what: Some(what) };
    helper.is_told(tells(told_at_device::What::Question(Question {
        title: "Acme Help".into(),
        who: "Test User".into(),
        message: "Please save.".into(),
        milliseconds: 60_000,
        allow_unanswered: false,
    })));
    let question = appears(&server, &before);
    let asked = size(&server, question).unwrap();
    // Another window does not stay on top of it.
    let root = server.setup().roots[0].root;
    let cover = server.generate_id().unwrap();
    let above = CreateWindowAux::new().override_redirect(1);
    let (depth, visual) = (x11rb::COPY_DEPTH_FROM_PARENT, x11rb::COPY_FROM_PARENT);
    let kind = WindowClass::INPUT_OUTPUT;
    server
        .create_window(depth, cover, root, 0, 0, 1280, 800, 0, kind, visual, &above)
        .unwrap();
    server.map_window(cover).unwrap();
    server.sync().unwrap();
    waits_for("on top again", || on_top(&server).last() == Some(&question));
    let both = [What::Allowed(false), What::Allowed(true)];
    clicks_until(&mut helper, &server, question, &both);
    server.destroy_window(cover).unwrap();
    server.sync().unwrap();

    helper.is_told(tells(told_at_device::What::Present(Present {
        who: "Test User".into(),
        since: 0,
        banner: true,
        may_end: true,
    })));
    // By its size: the banner's window may be given the same number.
    waits_for("closed", || {
        let sizes = on_top(&server).into_iter().map(|w| size(&server, w));
        !sizes.flatten().any(|s| s == asked)
    });
    let banner = appears(&server, &before);
    clicks_until(&mut helper, &server, banner, &[What::Ended(true)]);
    helper.child.kill().unwrap();
    waits_for("gone with the helper", || on_top(&server) == before);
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

/// Runs in the desktop that this test is at.
fn runs(command: &str) -> std::process::Output {
    let mut shell = Command::new("sh");
    shell.args(["-c", command]).stdin(Stdio::null());
    shell.output().unwrap()
}

/// `OUTPOST_TEST_WAYLAND` is a command that says yes to the desktop's question,
/// as somebody at the device would, or empty where that desktop was told
/// beforehand not to ask. `OUTPOST_TEST_TERMINAL` is one that runs what comes after
/// it in a terminal that fills the screen.
#[test]
fn a_wayland_desktop_is_asked_once() {
    let (Ok(yes), Ok(terminal)) = (
        std::env::var("OUTPOST_TEST_WAYLAND"),
        std::env::var("OUTPOST_TEST_TERMINAL"),
    ) else {
        eprintln!("skipped: OUTPOST_TEST_WAYLAND is not set");
        return;
    };
    let asked = Command::new(HELPER)
        .args(["helper", "abilities"])
        .output()
        .unwrap();
    let asks = !yes.is_empty();
    let code = if asks { 3 } else { 0 };
    assert_eq!(asked.status.code(), Some(code), "whether somebody is asked");

    let start = StartStream {
        all: true,
        codecs: vec![Codec::Tiles.into()],
        counts_bulk: true,
        knows_no_picture: true,
        ..StartStream::default()
    };
    let mut helper = Helper::new();
    helper.is_told(start.clone());
    let began = Instant::now();
    if asks {
        let asked = helper.says("the question", WITHIN, |said| match said {
            Body::NoPicture(n) => Some(n),
            Body::Displays(_) => panic!("nobody was asked"),
            _ => None,
        });
        assert!(asked.asked && !asked.over, "{asked:?}");
        eprintln!("asked after {:?}: {}", began.elapsed(), asked.reason);
    }
    let answered = std::thread::spawn(move || runs(&yes));
    let mut token = String::new();
    let displays = helper.says("the displays", Duration::from_secs(30), |said| match said {
        Body::RestoreToken(t) => {
            token = t.token;
            None
        }
        Body::Displays(d) => Some(d.displays),
        _ => None,
    });
    answered.join().unwrap();
    eprintln!("{displays:?}");
    assert!(!token.is_empty() && !displays.is_empty());
    helper.says("a picture", WITHIN, |said| match said {
        Body::FramePart(_) => Some(()),
        _ => None,
    });
    let able = helper.able.clone().unwrap();
    for one in &able.list {
        eprintln!("{:?}: {}", one.can(), one.unavailable);
    }
    let why = |can: Can| able.list.iter().find(|a| a.can() == can).unwrap();
    assert_eq!(why(Can::Control).unavailable, "");
    assert_ne!(why(Can::BlankScreens).unavailable, "");

    // A terminal that keeps what is typed there.
    let dir = tempfile::tempdir().unwrap();
    let typed = dir.path().join("typed");
    let keeps = format!("{terminal} 'cat > {}' > /dev/null 2>&1 &", typed.display());
    runs(&keeps);
    waits_for("open", || typed.exists());
    std::thread::sleep(Duration::from_secs(1));
    let (x, y) = (displays[0].width / 2, displays[0].height / 2);
    helper.is_told(PointerMoved {
        x,
        y,
        ..PointerMoved::default()
    });
    helper.says("where the pointer is", WITHIN, |said| match said {
        Body::CursorMoved(c) if c.x.abs_diff(x.cast_signed()) <= 1 => Some(()),
        _ => None,
    });
    for down in [true, false] {
        helper.is_told(PointerButton {
            x,
            y,
            button: pointer_button::Button::Left.into(),
            down,
            ..PointerButton::default()
        });
    }
    // The window gets the keyboard for that.
    std::thread::sleep(Duration::from_millis(500));
    for key in [0x23, 0x12, 0x26, 0x26, 0x18, 0x1c] {
        helper.key(key, true);
        helper.key(key, false);
    }
    let holds = |text: &str| {
        waits_for(text, || {
            std::fs::read_to_string(&typed).is_ok_and(|t| t.ends_with(text))
        });
    };
    holds("hello\n");
    helper.is_told(TypeText {
        text: "Size: {5} \"m\"\n".into(),
    });
    holds("Size: {5} \"m\"\n");
    // What the keyboard there lacks is not left out without a word.
    helper.is_told(TypeText {
        text: "a日b".into(),
    });
    helper.says("that it cannot be typed", WITHIN, |said| match said {
        Body::Notice(n) => n.text.contains("no key for some").then_some(()),
        _ => None,
    });
    std::thread::sleep(Duration::from_millis(300));
    helper.key(0x1c, true);
    helper.key(0x1c, false);
    holds("ab\n");

    // Both ways.
    helper.turns_on(Switch::ShareClipboard);
    std::thread::sleep(Duration::from_millis(500));
    let part = ClipboardPart {
        data: b"from the viewer"[..].into(),
        size: 15,
        ..ClipboardPart::default()
    };
    helper.is_told(part);
    waits_for("on the clipboard", || {
        runs("timeout 2 wl-paste --no-newline").stdout == b"from the viewer"
    });
    runs("printf 'from the device' | wl-copy > /dev/null 2>&1");
    let copied = helper.says("what was copied", WITHIN, |said| match said {
        Body::ClipboardPart(part) => Some(part.data),
        _ => None,
    });
    assert_eq!(copied, b"from the device"[..]);

    // Whoever is remembered is not asked, and what one held that was killed is
    // let go of.
    helper.key(0x1e, true);
    std::thread::sleep(Duration::from_millis(300));
    drop(helper);
    let mut next = Helper::with(&token);
    let began = Instant::now();
    next.is_told(start);
    next.says("a picture without a question", WITHIN, |said| match said {
        Body::NoPicture(n) => panic!("{n:?}"),
        Body::FramePart(_) => Some(()),
        _ => None,
    });
    eprintln!("a picture without a question after {:?}", began.elapsed());
    for _ in 0..2 {
        next.key(0x1c, true);
        next.key(0x1c, false);
        std::thread::sleep(Duration::from_millis(500));
    }
    // The second line has nothing in it.
    holds("a\n\n");
}
