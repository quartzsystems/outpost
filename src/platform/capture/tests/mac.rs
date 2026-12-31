// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A Mac's screen, with a window of this test on it: only where
//! `OUTPOST_TEST_INPUT` says that nobody works there, as on CI's runners. What
//! needs Screen Recording is only tried where that is allowed. Windows belong
//! to a program's first thread, so this is one without the usual harness.

#![allow(clippy::unwrap_used, clippy::print_stdout, clippy::print_stderr)]

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--list") {
        if !args.iter().any(|a| a == "--ignored") {
            println!("the_screen_of_a_mac: test");
        }
        return;
    }
    if args.first().is_some_and(|a| a == "dark") {
        mac::stays_dark();
    }
    if std::env::var_os("OUTPOST_TEST_INPUT").is_none() {
        eprintln!("skipped: OUTPOST_TEST_INPUT is not set");
        return;
    }
    capture::run_app(|| i32::from(std::panic::catch_unwind(mac::all).is_err()));
}

#[cfg(target_os = "macos")]
mod mac {
    use std::{
        io::{BufRead, BufReader},
        process::{Command, Stdio},
        sync::{Arc, mpsc},
        thread,
        time::{Duration, Instant},
    };

    use capture::{Bitmap, Board, Change, Cover, Shared, Source};
    use objc2_core_foundation::CGPoint;
    use objc2_core_graphics::CGWarpMouseCursorPosition;

    const RED: [u8; 3] = [0, 0, 255];
    const GREEN: [u8; 3] = [0, 255, 0];
    const LIMIT: Duration = Duration::from_secs(10);

    fn of(color: [u8; 3]) -> Arc<Bitmap> {
        let mut bitmap = Bitmap::new(64, 64);
        for pixel in bitmap.data.as_chunks_mut::<4>().0 {
            pixel[..3].copy_from_slice(&color);
        }
        Arc::new(bitmap)
    }

    /// Whether the middle of the picture is about this color: a display has its
    /// own idea of each.
    fn is(bitmap: &Bitmap, color: [u8; 3]) -> bool {
        let at = ((bitmap.height / 2) * bitmap.width + bitmap.width / 2) as usize * 4;
        let pixel = &bitmap.data[at..at + 3];
        pixel.iter().zip(color).all(|(a, b)| a.abs_diff(b) < 90)
    }

    fn until(source: &mut dyn Source, wanted: impl Fn(&Change) -> bool) -> (Change, Duration) {
        let began = Instant::now();
        while began.elapsed() < LIMIT {
            let change = source.next(Duration::from_millis(100)).unwrap();
            if wanted(&change) {
                return (change, began.elapsed());
            }
        }
        panic!("nothing within {LIMIT:?}");
    }

    fn shows(source: &mut dyn Source, color: [u8; 3]) -> Duration {
        let shown = |c: &Change| {
            let picture = c.picture.as_ref();
            picture.is_some_and(|p| is(&p.pixels.to_memory().unwrap(), color))
        };
        until(source, shown).1
    }

    pub fn all() {
        displays();
        blanking();
        board_tells_when_it_is_closed_by_nobody();
        if !capture::may_see() {
            eprintln!("skipped: Screen Recording is not allowed here");
            assert!(capture::open(0).is_err(), "it is said, not shown as black");
            return;
        }
        a_display_shows_what_changes();
        the_cursor_is_told_by_itself();
        our_own_windows_are_not_shared();
        a_window_is_shared();
    }

    fn displays() {
        let displays = capture::displays().unwrap();
        assert_eq!(
            capture::displays().unwrap(),
            displays,
            "the same every time"
        );
        let primary = displays.iter().find(|d| d.primary).unwrap();
        assert_eq!((primary.x, primary.y), (0, 0));
        for d in &displays {
            println!("{d:?}");
            assert!(d.id != 0 && d.width > 0 && d.height > 0);
            assert_eq!(displays.iter().filter(|o| o.id == d.id).count(), 1);
        }
    }

    fn brightest() -> Vec<f32> {
        let places = capture::places().unwrap();
        let all = places.iter().map(|p| capture::brightest(p.raw).unwrap());
        all.collect()
    }

    /// The other process of `blanking`.
    pub fn stays_dark() -> ! {
        let _cover = Cover::new(|e| panic!("{e}")).unwrap();
        println!("dark");
        loop {
            thread::park();
        }
    }

    fn blanking() {
        if let Err(e) = capture::can_cover() {
            eprintln!("skipped: {e}");
            return;
        }
        let before = brightest();
        let cover = Cover::new(|e| panic!("{e}")).unwrap();
        assert!(brightest().iter().all(|b| *b <= 0.0));
        drop(cover);
        assert_eq!(brightest(), before);

        // Nobody is left to take it back: the system does.
        let mut other = Command::new(std::env::current_exe().unwrap())
            .arg("dark")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        let mut out = BufReader::new(other.stdout.take().unwrap());
        out.read_line(&mut line).unwrap();
        assert_eq!(line, "dark\n");
        other.kill().unwrap();
        other.wait().unwrap();
        let began = Instant::now();
        while brightest() != before {
            assert!(began.elapsed() < LIMIT, "the displays stayed dark");
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn board_tells_when_it_is_closed_by_nobody() {
        let (tell, told) = mpsc::channel();
        let board = Board::open("A test\nof Outpost", move || {
            let _ = tell.send(());
        })
        .unwrap();
        board.show(of(RED));
        drop(board);
        assert!(told.recv().is_err(), "it was not somebody there");
    }

    fn a_display_shows_what_changes() {
        let board = Board::open("Outpost", || {}).unwrap();
        board.show(of(RED));
        let mut source = capture::open(0).unwrap();
        println!("{}: {:?}", source.name(), source.size());
        shows(&mut *source, RED);
        board.show(of(GREEN));
        let took = shows(&mut *source, GREEN);
        println!("seen after {took:?}");
        assert!(took < Duration::from_secs(1), "{took:?}");
    }

    fn the_cursor_is_told_by_itself() {
        let places = capture::places().unwrap();
        let on = places.iter().find(|p| p.display.primary).unwrap();
        let point = |x, y| {
            let (x, y) = on.point(x, y);
            CGWarpMouseCursorPosition(CGPoint { x, y });
        };
        point(300, 200);
        let mut source = capture::open(0).unwrap();
        let (first, _) = until(&mut *source, |c| c.shape.is_some());
        let shape = first.shape.unwrap();
        assert_eq!(shape.rgba.len() as u32, shape.width * shape.height * 4);
        assert!(shape.rgba.as_chunks::<4>().0.iter().any(|p| p[3] > 0));
        point(320, 240);
        until(&mut *source, |c| {
            c.cursor
                .is_some_and(|c| (c.x, c.y, c.visible) == (320, 240, true))
        });
    }

    fn our_own_windows_are_not_shared() {
        let board = Board::open("Outpost's own", || {}).unwrap();
        board.show(of(RED));
        let mut source = capture::open(0).unwrap();
        shows(&mut *source, RED);
        let offers = capture::offers().unwrap();
        assert!(offers.iter().all(|o| !o.name.contains("Outpost's own")));
        let display = offers[0].what;
        assert!(matches!(display, Shared::Display(_)));
        let mut shared = capture::open_shared(display).unwrap();
        let (change, _) = until(&mut *shared, |c| c.picture.is_some());
        let picture = change.picture.unwrap().pixels.to_memory().unwrap();
        assert!(!is(&picture, RED), "it is in the picture");
    }

    /// Whatever there is on this computer.
    fn a_window_is_shared() {
        let offers = capture::offers().unwrap();
        println!("{offers:?}");
        let mut windows = offers
            .iter()
            .filter(|o| matches!(o.what, Shared::Window(_)));
        let Some(window) = windows.next() else {
            eprintln!("skipped: there is no window here");
            return;
        };
        let mut shared = capture::open_shared(window.what).unwrap();
        let (change, _) = until(&mut *shared, |c| c.picture.is_some());
        let picture = change.picture.unwrap();
        assert_eq!((picture.width, picture.height), shared.size());
    }
}
