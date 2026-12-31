// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! An X server's screen and its windows, with windows of these tests on it:
//! only where `OUTPOST_TEST_INPUT` says that nobody works there, as on CI's
//! runners.

#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::print_stderr)]

use std::{
    process,
    sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc},
    time::{Duration, Instant},
};

use capture::{Bitmap, Board, Change, Error, Shared, Source};
use x11rb::{
    COPY_DEPTH_FROM_PARENT, COPY_FROM_PARENT, NONE,
    connection::Connection,
    protocol::{
        randr::{ConnectionExt as _, MonitorInfo},
        screensaver::ConnectionExt as _,
        xproto::{
            AtomEnum, Blanking, ChangeWindowAttributesAux, ClientMessageEvent, ConfigureWindowAux,
            ConnectionExt as _, CreateWindowAux, EventMask, Exposures, PropMode, ScreenSaver,
            WindowClass,
        },
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

const RED: u32 = 0xff_0000;
const GREEN: u32 = 0x00_ff00;
const BLUE: u32 = 0x00_00ff;

/// One at a time: they share a screen.
fn alone() -> Option<MutexGuard<'static, ()>> {
    static ONE: Mutex<()> = Mutex::new(());
    if std::env::var_os("OUTPOST_TEST_INPUT").is_none() {
        eprintln!("skipped: OUTPOST_TEST_INPUT is not set");
        return None;
    }
    Some(ONE.lock().unwrap_or_else(PoisonError::into_inner))
}

/// A window of one color, in front of all others.
struct Window {
    server: RustConnection,
    root: u32,
    id: u32,
}

impl Window {
    fn new(color: u32, (x, y): (i16, i16), (width, height): (u16, u16)) -> Self {
        let (server, screen) = x11rb::connect(None).unwrap();
        let root = server.setup().roots[screen].root;
        let id = server.generate_id().unwrap();
        let how = CreateWindowAux::new()
            .override_redirect(1)
            .background_pixel(color);
        server
            .create_window(
                COPY_DEPTH_FROM_PARENT,
                id,
                root,
                x,
                y,
                width,
                height,
                0,
                WindowClass::INPUT_OUTPUT,
                COPY_FROM_PARENT,
                &how,
            )
            .unwrap();
        server.map_window(id).unwrap();
        server.sync().unwrap();
        Self { server, root, id }
    }

    fn color(&self, color: u32) {
        let how = ChangeWindowAttributesAux::new().background_pixel(color);
        self.server.change_window_attributes(self.id, &how).unwrap();
        self.server.clear_area(false, self.id, 0, 0, 0, 0).unwrap();
        self.server.sync().unwrap();
    }

    fn point(&self, x: i16, y: i16) {
        self.server
            .warp_pointer(NONE, self.root, 0, 0, 0, 0, x, y)
            .unwrap();
        self.server.sync().unwrap();
    }

    fn shared(&self) -> Shared {
        Shared::Window(self.id as isize)
    }
}

fn color(bitmap: &Bitmap, x: u32, y: u32) -> u32 {
    let at = (y * bitmap.width + x) as usize * 4;
    let [b, g, r] = bitmap.data[at..at + 3].try_into().unwrap();
    u32::from_be_bytes([0, r, g, b])
}

/// The first change that is as wanted, and how long it took.
fn until(source: &mut dyn Source, wanted: impl Fn(&Change) -> bool) -> (Change, Duration) {
    let began = Instant::now();
    while began.elapsed() < Duration::from_secs(5) {
        let change = source.next(Duration::from_millis(100)).unwrap();
        if wanted(&change) {
            return (change, began.elapsed());
        }
    }
    panic!("nothing within 5 seconds");
}

fn shows(source: &mut dyn Source, x: u32, y: u32, wanted: u32) -> Duration {
    let is = |c: &Change| {
        let picture = c.picture.as_ref().map(|p| p.pixels.to_memory().unwrap());
        picture.is_some_and(|p| color(&p, x, y) == wanted)
    };
    until(source, is).1
}

fn quiet(source: &mut dyn Source) {
    let began = Instant::now();
    while began.elapsed() < Duration::from_secs(5) {
        let change = source.next(Duration::from_millis(300)).unwrap();
        if change.picture.is_none() && change.cursor.is_none() && change.shape.is_none() {
            return;
        }
    }
    panic!("there is always something new");
}

/// What it says once it is not as it was.
fn lost(source: &mut dyn Source) -> String {
    let began = Instant::now();
    while began.elapsed() < Duration::from_secs(5) {
        match source.next(Duration::from_millis(100)) {
            Ok(_) => {}
            Err(Error::Lost(why)) => return why,
            Err(e) => panic!("{e}"),
        }
    }
    panic!("it was not noticed within 5 seconds");
}

#[test]
fn a_display_shows_what_changes_both_ways() {
    let Some(_one) = alone() else { return };
    let displays = capture::displays().unwrap();
    assert_eq!(
        capture::displays().unwrap(),
        displays,
        "the same every time"
    );
    let primary = displays.iter().find(|d| d.primary).unwrap();
    let window = Window::new(RED, (30, 41), (200, 100));
    for mut source in [
        capture::open(0).unwrap(),
        capture::open_plain(primary).unwrap(),
    ] {
        let source = &mut *source;
        assert_eq!(source.size(), (primary.width, primary.height));
        window.color(RED);
        shows(source, 31, 42, RED);
        quiet(source);
        window.color(GREEN);
        let took = shows(source, 229, 140, GREEN);
        eprintln!("{}: seen after {took:?}", source.name());
        assert!(took < Duration::from_millis(500), "{took:?}");
    }
}

#[test]
fn the_cursor_is_told_by_itself() {
    let Some(_one) = alone() else { return };
    let window = Window::new(RED, (0, 0), (10, 10));
    window.point(300, 200);
    let mut source = capture::open(0).unwrap();
    let (first, _) = until(&mut *source, |c| c.shape.is_some());
    let shape = first.shape.unwrap();
    assert_eq!(shape.rgba.len() as u32, shape.width * shape.height * 4);
    assert!(shape.rgba.as_chunks::<4>().0.iter().any(|p| p[3] > 0));
    let at = first.cursor.unwrap();
    assert_eq!((at.x, at.y, at.visible), (300, 200, true));
    quiet(&mut *source);
    window.point(310, 220);
    let (moved, _) = until(&mut *source, |c| c.cursor.is_some());
    let at = moved.cursor.unwrap();
    assert_eq!((at.x, at.y), (310, 220));
    assert!(moved.picture.is_none(), "the picture is without it");
}

#[test]
fn each_monitor_is_a_display_of_its_own() {
    let Some(_one) = alone() else { return };
    let (server, screen) = x11rb::connect(None).unwrap();
    let root = server.setup().roots[screen].root;
    server.randr_query_version(1, 5).unwrap().reply().unwrap();
    let monitor = |name: &str, primary, x| {
        let name = server.intern_atom(false, name.as_bytes()).unwrap();
        MonitorInfo {
            name: name.reply().unwrap().atom,
            primary,
            x,
            width: 320,
            height: 200,
            ..MonitorInfo::default()
        }
    };
    let (left, right) = (monitor("left", false, 0), monitor("right", true, 320));
    let names = [left.name, right.name];
    server
        .randr_set_monitor(root, left)
        .unwrap()
        .check()
        .unwrap();
    server
        .randr_set_monitor(root, right)
        .unwrap()
        .check()
        .unwrap();

    let displays = capture::displays().unwrap();
    let find = |name: &str| displays.iter().find(|d| d.name == name).unwrap().clone();
    let (left, right) = (find("left"), find("right"));
    assert_ne!(left.id, right.id);
    assert_eq!((right.x, right.width, right.height), (320, 320, 200));
    assert_eq!(displays.iter().filter(|d| d.primary).count(), 1);

    let _on_both = Window::new(BLUE, (300, 0), (40, 20));
    let mut sources = [left.id, right.id].map(|id| capture::open(id).unwrap());
    shows(&mut *sources[0], 319, 0, BLUE);
    shows(&mut *sources[1], 0, 0, BLUE);
    sources.iter_mut().for_each(|s| quiet(&mut **s));
    let _on_the_right = Window::new(GREEN, (400, 0), (40, 20));
    shows(&mut *sources[1], 80, 0, GREEN);
    let other = sources[0].next(Duration::from_millis(100)).unwrap();
    assert!(other.picture.is_none(), "nothing changed on that one");

    for name in names {
        server.randr_delete_monitor(root, name).unwrap();
    }
    server.sync().unwrap();
    assert!(capture::open(left.id).is_err());
}

#[test]
fn a_window_is_shared_whatever_is_in_front_of_it() {
    let Some(_one) = alone() else { return };
    let window = Window::new(RED, (50, 60), (201, 101));
    let _over_it = Window::new(BLUE, (0, 0), (400, 300));
    window.point(500, 400);
    let mut source = capture::open_shared(window.shared()).unwrap();
    assert_eq!(source.size(), (200, 100), "even sides");
    shows(&mut *source, 100, 50, RED);
    window.color(GREEN);
    shows(&mut *source, 100, 50, GREEN);

    // The cursor is in the picture, and gone from it again.
    window.point(150, 110);
    let differs = |c: &Change| {
        let picture = c.picture.as_ref().map(|p| p.pixels.to_memory().unwrap());
        picture.is_some_and(|p| (0..200).any(|x| (0..100).any(|y| color(&p, x, y) != GREEN)))
    };
    let (with, _) = until(&mut *source, differs);
    assert!(with.cursor.is_none() && with.shape.is_none());
    window.point(500, 400);
    until(&mut *source, |c| c.picture.is_some() && !differs(c));

    let how = ConfigureWindowAux::new().width(300);
    window.server.configure_window(window.id, &how).unwrap();
    window.server.sync().unwrap();
    assert_eq!(lost(&mut *source), "it changed its size");
    let mut source = capture::open_shared(window.shared()).unwrap();
    assert_eq!(source.size(), (300, 100));
    shows(&mut *source, 299, 99, GREEN);
    let what = window.shared();
    drop(window);
    assert_eq!(lost(&mut *source), "it is not there any more");
    assert!(matches!(capture::open_shared(what), Err(Error::Failed(_))));
}

#[test]
fn others_windows_are_offered_and_our_own_are_not() {
    let Some(_one) = alone() else { return };
    let ours = Window::new(RED, (0, 0), (50, 50));
    let server = &ours.server;
    let atom = |name: &str| {
        let atom = server.intern_atom(false, name.as_bytes()).unwrap();
        atom.reply().unwrap().atom
    };
    // As a window manager and a program would say. Nobody manages these.
    let (list, pid, name) = (
        atom("_NET_CLIENT_LIST_STACKING"),
        atom("_NET_WM_PID"),
        atom("_NET_WM_NAME"),
    );
    let (text, cardinal, window) = (atom("UTF8_STRING"), AtomEnum::CARDINAL, AtomEnum::WINDOW);
    let theirs = Window::new(BLUE, (60, 0), (50, 50));
    for (w, process, title) in [
        (ours.id, process::id(), "ours"),
        (theirs.id, 1, "their título"),
    ] {
        server
            .change_property32(PropMode::REPLACE, w, pid, cardinal, &[process])
            .unwrap();
        server
            .change_property8(PropMode::REPLACE, w, name, text, title.as_bytes())
            .unwrap();
    }
    server
        .change_property32(
            PropMode::REPLACE,
            ours.root,
            list,
            window,
            &[ours.id, theirs.id],
        )
        .unwrap();
    server.sync().unwrap();
    assert_eq!(capture::cannot_share(), None);
    let offers = capture::offers().unwrap();
    assert!(matches!(offers[0].what, Shared::Display(_)));
    assert!(offers[0].name.starts_with("Monitor 1: "), "{offers:?}");
    let windows: Vec<_> = offers
        .iter()
        .filter(|o| matches!(o.what, Shared::Window(_)))
        .collect();
    assert_eq!(windows.len(), 1, "{windows:?}");
    assert_eq!(windows[0].name, "their título");
    assert_eq!(windows[0].what, theirs.shared());
}

#[test]
fn a_board_shows_the_picture_and_says_when_it_is_closed() {
    let Some(_one) = alone() else { return };
    let (server, screen) = x11rb::connect(None).unwrap();
    let root = server.setup().roots[screen].root;
    let atom = |name: &str| {
        let atom = server.intern_atom(false, name.as_bytes()).unwrap();
        atom.reply().unwrap().atom
    };
    // The window manager lists it, if there is one; else it is on the root.
    let name = atom("_NET_WM_NAME");
    let find = |title: &str| {
        let mut all = vec![root];
        while let Some(window) = all.pop() {
            let named = server.get_property(false, window, name, AtomEnum::ANY, 0, 99);
            let named = named.unwrap().reply();
            if named.is_ok_and(|n| n.value == title.as_bytes()) {
                return Some(window);
            }
            if let Ok(tree) = server.query_tree(window).unwrap().reply() {
                all.extend(tree.children);
            }
        }
        None
    };
    let (say, closed) = mpsc::channel();
    let board = Board::open("One\nshows", move || say.send(()).unwrap()).unwrap();
    let mut picture = Bitmap::new(64, 64);
    for pixel in picture.data.as_chunks_mut::<4>().0 {
        *pixel = [10, 200, 90, 0];
    }
    board.show(Arc::new(picture));
    let window = find("One shows").unwrap();
    let since = Instant::now();
    let mut source = loop {
        match capture::open_shared(Shared::Window(window as isize)) {
            Ok(source) => break source,
            Err(e) => assert!(since.elapsed() < Duration::from_secs(5), "{e}"),
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let (width, height) = source.size();
    // Not in the middle: the pointer may be there, and is in the picture.
    let took = shows(&mut *source, width / 2, height / 4, 0x5a_c80a);
    eprintln!("the picture is there after {took:?}");
    assert!(closed.try_recv().is_err());
    // As a window manager says it.
    let close = [atom("WM_DELETE_WINDOW"), 0, 0, 0, 0];
    let message = ClientMessageEvent::new(32, window, atom("WM_PROTOCOLS"), close);
    server
        .send_event(false, window, EventMask::NO_EVENT, message)
        .unwrap();
    server.sync().unwrap();
    closed.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(lost(&mut *source), "it is not there any more");
    drop(board);
    // Closed from here, nobody is told.
    let (say, closed) = mpsc::channel::<()>();
    drop(Board::open("Another", move || say.send(()).unwrap()).unwrap());
    assert!(closed.try_recv().is_err());
    assert_eq!(find("Another"), None);
}

#[test]
fn the_screen_stays_on_for_as_long_as_it_is_wanted() {
    let Some(_one) = alone() else { return };
    let (server, screen) = x11rb::connect(None).unwrap();
    let root = server.setup().roots[screen].root;
    let idle = || {
        let about = server.screensaver_query_info(root).unwrap();
        about.reply().unwrap().state == 1
    };
    let before = server.get_screen_saver().unwrap().reply().unwrap();
    let set = |timeout| {
        server
            .set_screen_saver(timeout, 0, Blanking::PREFERRED, Exposures::DEFAULT)
            .unwrap();
        server.sync().unwrap();
    };
    set(1);
    let lit = capture::Lit::new().unwrap();
    std::thread::sleep(Duration::from_millis(2500));
    assert!(!idle(), "it went off");
    drop(lit);
    let since = Instant::now();
    while !idle() {
        assert!(
            since.elapsed() < Duration::from_secs(5),
            "it is still kept on"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    set(before.timeout.cast_signed());
    server.force_screen_saver(ScreenSaver::RESET).unwrap();
    server.sync().unwrap();
}
