// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Real input into a window of our own. It takes the mouse and the keyboard
//! of the machine it runs on, so it only does anything where
//! `OUTPOST_TEST_INPUT` is set: on CI's runners.

#![cfg(windows)]
#![allow(
    unsafe_code,
    clippy::unwrap_used,
    clippy::undocumented_unsafe_blocks,
    clippy::print_stderr
)]

use std::{
    cell::RefCell,
    ptr::{null, null_mut},
    time::{Duration, Instant},
};

use input::{Act, Button, Hands};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        UI::WindowsAndMessaging::{
            BS_DEFPUSHBUTTON, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
            ES_AUTOHSCROLL, ES_PASSWORD, FindWindowExW, GetClassNameW, GetForegroundWindow,
            GetWindowTextW, IDOK, IsDialogMessageW, IsIconic, MSG, PM_REMOVE, PeekMessageW,
            RegisterClassW, SW_MINIMIZE, SW_SHOW, SetForegroundWindow, ShowWindow,
            TranslateMessage, WM_CHAR, WM_COMMAND, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN,
            WM_LBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_XBUTTONDOWN,
            WM_XBUTTONUP, WNDCLASSW, WS_CHILD, WS_EX_TOPMOST, WS_POPUP, WS_TABSTOP, WS_VISIBLE,
        },
    },
    w,
};

thread_local! {
    static HEARD: RefCell<Vec<(u32, WPARAM, LPARAM)>> = const { RefCell::new(Vec::new()) };
}

unsafe extern "system" fn hear(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    HEARD.with_borrow_mut(|h| h.push((message, w, l)));
    unsafe { DefWindowProcW(window, message, w, l) }
}

/// Windows 11 opens a terminal now and then, which takes the keyboard.
fn put_terminals_away() {
    let class = w!("CASCADIA_HOSTING_WINDOW_CLASS");
    let mut window = null_mut();
    loop {
        window = unsafe { FindWindowExW(null_mut(), window, class, null()) };
        if window.is_null() {
            return;
        }
        if unsafe { IsIconic(window) } == 0 {
            unsafe { ShowWindow(window, SW_MINIMIZE) };
        }
    }
}

/// The class of the window that has the keyboard.
fn in_front() -> String {
    let mut name = [0u16; 64];
    let length = unsafe { GetClassNameW(GetForegroundWindow(), name.as_mut_ptr(), 64) };
    String::from_utf16_lossy(&name[..length as usize])
}

fn pump(until: impl Fn(&[(u32, WPARAM, LPARAM)]) -> bool) -> bool {
    let limit = Instant::now() + Duration::from_secs(5);
    while Instant::now() < limit {
        let mut message = MSG::default();
        while unsafe { PeekMessageW(&raw mut message, null_mut(), 0, 0, PM_REMOVE) } != 0 {
            unsafe {
                TranslateMessage(&raw const message);
                DispatchMessageW(&raw const message);
            };
        }
        if HEARD.with_borrow(|h| until(h)) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    false
}

#[test]
fn a_window_gets_what_is_sent() {
    if std::env::var_os("OUTPOST_TEST_INPUT").is_none() {
        eprintln!("skipped: OUTPOST_TEST_INPUT is not set");
        return;
    }
    let class = WNDCLASSW {
        lpfnWndProc: Some(hear),
        lpszClassName: w!("OutpostInputTest"),
        ..WNDCLASSW::default()
    };
    let window = unsafe {
        RegisterClassW(&raw const class);
        CreateWindowExW(
            WS_EX_TOPMOST,
            w!("OutpostInputTest"),
            w!("Outpost"),
            WS_POPUP,
            100,
            100,
            400,
            300,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        )
    };
    assert!(!window.is_null());
    unsafe {
        ShowWindow(window, SW_SHOW);
        SetForegroundWindow(window);
    }
    // The hands follow to the desktop with the input, which a thread with
    // windows cannot: they are another's, as in the helper.
    let (act, acts) = std::sync::mpsc::channel::<Act>();
    let hands = std::thread::spawn(move || {
        let mut hands = Hands::new(input::open());
        // Whoever blocks the device's own input goes on acting.
        hands.block(true).unwrap();
        assert!(!hands.was_unblocked());
        for act in acts {
            hands.act(act).unwrap();
        }
        assert!(!hands.was_unblocked());
        drop(hands);
        let mut others = input::open();
        assert!(!others.is_blocked(), "it is undone");
    });
    let left = |down| Act::Button {
        button: Button::Left,
        down,
    };
    let back = |down| Act::Button {
        button: Button::Back,
        down,
    };
    // A click makes ours the window that has the keyboard.
    for a in [
        Act::Move { x: 150, y: 130 },
        left(true),
        left(false),
        Act::Move { x: 163, y: 177 },
        back(true),
        back(false),
        Act::Wheel {
            vertical: -240,
            horizontal: 0,
        },
        Act::Wheel {
            vertical: 0,
            horizontal: 120,
        },
    ] {
        act.send(a).unwrap();
    }
    let has = |h: &[(u32, WPARAM, LPARAM)], what| h.iter().any(|(m, ..)| *m == what);
    let all = [
        WM_LBUTTONDOWN,
        WM_LBUTTONUP,
        WM_XBUTTONDOWN,
        WM_XBUTTONUP,
        WM_MOUSEWHEEL,
        WM_MOUSEHWHEEL,
    ];
    let heard = pump(|h| all.iter().all(|m| has(h, *m)));
    let what = HEARD.with_borrow(Clone::clone);
    assert!(heard, "{what:x?}");
    // To the pixel.
    assert!(
        what.iter()
            .any(|(m, _, l)| *m == WM_MOUSEMOVE && *l == (77 << 16 | 63)),
        "{what:x?}"
    );
    assert_eq!(unsafe { GetForegroundWindow() }, window);
    // The letter A, by its place, and the right Ctrl, which is let go of when
    // nobody is there any more.
    let key = |code, extended, down| Act::Key {
        code,
        extended,
        down,
    };
    act.send(key(0x1e, false, true)).unwrap();
    act.send(key(0x1e, false, false)).unwrap();
    act.send(key(0x1d, true, true)).unwrap();
    drop(act);
    hands.join().unwrap();
    let of = |h: &[(u32, WPARAM, LPARAM)], what, scan: isize| {
        h.iter()
            .any(|(m, _, l)| *m == what && l >> 16 & 0x1ff == scan)
    };
    let heard = pump(|h| {
        of(h, WM_KEYDOWN, 0x1e)
            && of(h, WM_KEYUP, 0x1e)
            && of(h, WM_KEYDOWN, 0x11d)
            && of(h, WM_KEYUP, 0x11d)
    });
    assert!(heard, "{:x?}", HEARD.with_borrow(Clone::clone));
    // A text: what the layout has by its keys, the rest by value.
    HEARD.with_borrow_mut(Vec::clear);
    let text = "Ab1!é€\t\n";
    std::thread::spawn(move || {
        let mut hands = Hands::new(input::open());
        for c in text.chars() {
            hands.act(Act::Type(c)).unwrap();
        }
    })
    .join()
    .unwrap();
    let typed = |h: &[(u32, WPARAM, LPARAM)]| -> String {
        let letters = h.iter().filter(|(m, ..)| *m == WM_CHAR);
        let units: Vec<u16> = letters.map(|(_, w, _)| *w as u16).collect();
        String::from_utf16_lossy(&units).replace('\r', "\n")
    };
    let heard = pump(|h| typed(h).chars().count() == text.chars().count());
    let what = HEARD.with_borrow(Clone::clone);
    assert!(heard && typed(&what) == text, "{:?}", typed(&what));
    unsafe { DestroyWindow(window) };
}

/// Takes the clipboard, so it is for CI's runners as well.
#[test]
fn what_is_copied_is_heard_but_not_from_before_nor_what_is_secret() {
    use input::clipboard::{Copied, Put, open};
    if std::env::var_os("OUTPOST_TEST_INPUT").is_none() {
        eprintln!("skipped: OUTPOST_TEST_INPUT is not set");
        return;
    }
    let within = Duration::from_secs(5);
    let (say, theirs) = std::sync::mpsc::channel();
    let one = open(Box::new(move |c| say.send(c).unwrap())).unwrap();
    one.put(Put::Text("from before".into()));
    let until = Instant::now() + within;
    while one.read().unwrap() != Some(Copied::Text("from before".into())) {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(10));
    }
    let (say, ours) = std::sync::mpsc::channel();
    let other = open(Box::new(move |c| say.send(c).unwrap())).unwrap();
    assert!(ours.recv_timeout(Duration::from_millis(300)).is_err());
    // Each hears the other, and not itself.
    one.put(Put::Text("one\r\n€😀".into()));
    let heard = ours.recv_timeout(within).unwrap();
    assert_eq!(heard, Copied::Text("one\r\n€😀".into()));
    other.put(Put::Text("two".into()));
    let heard = theirs.recv_timeout(within).unwrap();
    assert_eq!(heard, Copied::Text("two".into()));
    // From a system whose lines end otherwise.
    one.put(Put::Text("a\nb\r\nc".into()));
    let heard = ours.recv_timeout(within).unwrap();
    assert_eq!(heard, Copied::Text("a\r\nb\r\nc".into()));
    other.put(Put::Text("two".into()));
    let heard = theirs.recv_timeout(within).unwrap();
    assert_eq!(heard, Copied::Text("two".into()));
    // The same again changes nothing: it would go around forever.
    one.put(Put::Text("two".into()));
    assert!(ours.recv_timeout(Duration::from_millis(300)).is_err());
    // A picture, as it is, and as programs have it that know no PNG.
    let mut bitmap = capture::Bitmap::new(33, 7);
    for (i, v) in bitmap.data.iter_mut().enumerate() {
        *v = if i % 4 == 3 { 255 } else { (i % 251) as u8 };
    }
    let png = bitmap.to_png().unwrap();
    one.put(Put::Picture(png.clone()));
    assert_eq!(ours.recv_timeout(within).unwrap(), Copied::Picture(png));
    let again = "Add-Type -AssemblyName System.Windows.Forms;\
        $i = [System.Windows.Forms.Clipboard]::GetImage();\
        $b = New-Object System.Drawing.Bitmap $i;\
        [System.Windows.Forms.Clipboard]::SetImage($b)";
    let done = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-Sta", "-Command", again])
        .status();
    assert!(done.unwrap().success());
    let Copied::Picture(png) = ours.recv_timeout(within).unwrap() else {
        panic!("it is no picture");
    };
    assert_eq!(capture::Bitmap::from_png(&png).unwrap(), bitmap);
    // It may be put there twice: once by that program, and to outlive it.
    for hears in [&theirs, &ours] {
        while hears.recv_timeout(Duration::from_millis(300)).is_ok() {}
    }
    // As password managers do it.
    let marked = "Add-Type -AssemblyName System.Windows.Forms;\
        $d = New-Object System.Windows.Forms.DataObject;\
        $d.SetText('a password');\
        $d.SetData('ExcludeClipboardContentFromMonitorProcessing', 'x');\
        [System.Windows.Forms.Clipboard]::SetDataObject($d, $true)";
    let done = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-Sta", "-Command", marked])
        .status();
    assert!(done.unwrap().success());
    assert_eq!(one.read().unwrap(), Some(Copied::Text("a password".into())));
    let heard = ours.recv_timeout(Duration::from_millis(500));
    assert!(heard.is_err(), "{heard:?}");
}

/// A window that asks for a name, unless `name` is false, and a password, and
/// what is in it once somebody has pressed Enter.
fn asks_for(name: bool, user: &'static str, password: &'static str) -> Vec<String> {
    let class = WNDCLASSW {
        lpfnWndProc: Some(hear),
        lpszClassName: w!("OutpostSignInTest"),
        ..WNDCLASSW::default()
    };
    let create = |class, text, style, parent: HWND, id: usize, y| unsafe {
        CreateWindowExW(
            0,
            class,
            text,
            style,
            100,
            y,
            300,
            30,
            parent,
            id as _,
            null_mut(),
            null(),
        )
    };
    unsafe { RegisterClassW(&raw const class) };
    let window = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST,
            w!("OutpostSignInTest"),
            w!("Sign in"),
            WS_POPUP | WS_VISIBLE,
            100,
            100,
            500,
            300,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        )
    };
    assert!(!window.is_null());
    let field = WS_CHILD | WS_VISIBLE | WS_TABSTOP;
    let scrolls = ES_AUTOHSCROLL as u32;
    let mut fields = Vec::new();
    if name {
        // The nearest one is meant, and what is there is replaced.
        let other = create(w!("EDIT"), w!("other"), field | scrolls, window, 10, 10);
        let user = create(w!("EDIT"), w!("old"), field | scrolls, window, 11, 50);
        fields.extend([other, user]);
    }
    let hides = field | scrolls | ES_PASSWORD as u32;
    fields.push(create(w!("EDIT"), w!("old"), hides, window, 12, 90));
    let button = field | BS_DEFPUSHBUTTON as u32;
    create(w!("BUTTON"), w!("OK"), button, window, IDOK as usize, 130);
    put_terminals_away();
    unsafe { SetForegroundWindow(window) };
    HEARD.with_borrow_mut(Vec::clear);
    let types = std::thread::spawn(move || {
        // The click below may still wait to be taken when the name is typed.
        let mut hands = Hands::new(input::open());
        // A click makes ours the window that has the keyboard.
        for act in [
            Act::Move { x: 110, y: 390 },
            Act::Button {
                button: Button::Left,
                down: true,
            },
            Act::Button {
                button: Button::Left,
                down: false,
            },
        ] {
            hands.act(act).unwrap();
        }
        let mut screen = input::sign_in::open();
        let looked = screen.look();
        input::sign_in::sign_in(&mut hands, &mut *screen, user, password).map(|()| looked)
    });
    // The name may be typed twice, and each question be answered late.
    let limit = Instant::now() + Duration::from_secs(40);
    let entered = |h: &[(u32, WPARAM, LPARAM)]| {
        h.iter()
            .any(|(m, w, _)| *m == WM_COMMAND && *w == IDOK as usize)
    };
    while !HEARD.with_borrow(|h| entered(h)) && Instant::now() < limit {
        let mut message = MSG::default();
        while unsafe { PeekMessageW(&raw mut message, null_mut(), 0, 0, PM_REMOVE) } != 0 {
            unsafe {
                if IsDialogMessageW(window, &raw const message) == 0 {
                    TranslateMessage(&raw const message);
                    DispatchMessageW(&raw const message);
                }
            };
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let text = |field: &HWND| {
        let mut text = [0u16; 100];
        let length = unsafe { GetWindowTextW(*field, text.as_mut_ptr(), 100) };
        String::from_utf16_lossy(&text[..length as usize])
    };
    let texts = fields.iter().map(text).collect();
    let pressed = HEARD.with_borrow(|h| entered(h));
    if types.is_finished() || pressed {
        let looked = types.join().unwrap();
        eprintln!("{looked:?}");
        let front = in_front();
        assert!(
            pressed && looked.is_ok(),
            "{texts:?}, {looked:?}, in front: {front}"
        );
    }
    assert!(
        pressed,
        "nobody pressed Enter: {texts:?}, in front: {}",
        in_front()
    );
    unsafe { DestroyWindow(window) };
    texts
}

#[test]
fn a_name_and_a_password_go_where_they_are_asked_for() {
    if std::env::var_os("OUTPOST_TEST_INPUT").is_none() {
        eprintln!("skipped: OUTPOST_TEST_INPUT is not set");
        return;
    }
    let texts = asks_for(true, "HOME\\anna", "Pass wörd!");
    assert_eq!(texts, ["other", "HOME\\anna", "Pass wörd!"]);
    // Where the name is known already, it is not typed.
    assert_eq!(asks_for(false, "anna", "Pass wörd!"), ["Pass wörd!"]);
}
