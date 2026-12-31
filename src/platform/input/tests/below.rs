// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What File Explorer says is at a point. Opens its windows and puts a folder
//! on the desktop, so it only does anything where `OUTPOST_TEST_INPUT` is set:
//! on CI's runners.

#![cfg(windows)]
#![allow(
    unsafe_code,
    clippy::unwrap_used,
    clippy::undocumented_unsafe_blocks,
    clippy::print_stderr
)]

use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::Command,
    thread::sleep,
    time::{Duration, Instant},
};

use input::{
    Act, Button,
    below::{Below, below},
};
use service::contained::{Program, start_in_session};
use windows::{
    Win32::{
        System::{
            Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx},
            Variant::VARIANT,
        },
        UI::{
            Accessibility::{
                CUIAutomation8, IUIAutomation, TreeScope_Descendants, UIA_ControlTypePropertyId,
                UIA_ListItemControlTypeId, UIA_NamePropertyId,
            },
            WindowsAndMessaging::{
                FindWindowExW, FindWindowW, GetSystemMetrics, HWND_TOPMOST, IsIconic, SM_CYSCREEN,
                SW_MINIMIZE, SWP_SHOWWINDOW, SetWindowPos, ShowWindow,
            },
        },
    },
    core::{BSTR, PCWSTR, w},
};

/// Explorer takes more than 20 s for a window on GitHub's Windows on ARM.
const LIMIT: Duration = Duration::from_secs(60);

fn shell(script: &str) {
    let done = Command::new("powershell.exe")
        .args(["-NoProfile", "-Command", script])
        .status();
    assert!(done.unwrap().success(), "{script}");
}

/// Windows 11 opens a terminal now and then, over what is looked at.
fn put_terminals_away() {
    let class = w!("CASCADIA_HOSTING_WINDOW_CLASS");
    let mut after = None;
    while let Ok(window) = unsafe { FindWindowExW(None, after, class, PCWSTR::null()) } {
        if !unsafe { IsIconic(window) }.as_bool() {
            let _ = unsafe { ShowWindow(window, SW_MINIMIZE) };
        }
        after = Some(window);
    }
}

/// Waits until this gives something.
fn wait<T>(what: &str, is: impl Fn() -> Option<T>) -> T {
    let until = Instant::now() + LIMIT;
    loop {
        if let Some(found) = is() {
            return found;
        }
        assert!(Instant::now() < until, "not there: {what}");
        sleep(Duration::from_millis(200));
    }
}

/// Opens Explorer at `what`, on top of everything else. Its title is the
/// folder's name.
fn explorer(what: &str, title: &str) {
    // It hands this on and ends, with a code that says nothing.
    Command::new("explorer.exe").arg(what).status().unwrap();
    let name: Vec<u16> = title.encode_utf16().chain([0]).collect();
    let window = wait(title, || unsafe {
        // Windows 11 adds the program's name.
        let long: Vec<u16> = format!("{title} - File Explorer\0")
            .encode_utf16()
            .collect();
        [&name, &long]
            .into_iter()
            .find_map(|name| FindWindowW(w!("CabinetWClass"), PCWSTR(name.as_ptr())).ok())
    });
    unsafe { SetWindowPos(window, Some(HWND_TOPMOST), 40, 20, 900, 600, SWP_SHOWWINDOW) }.unwrap();
}

/// The middle of the item that has one of these names.
fn item(names: &[&str]) -> (i32, i32) {
    unsafe {
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).unwrap();
        let kind = VARIANT::from(UIA_ListItemControlTypeId.0);
        let listed = automation
            .CreatePropertyCondition(UIA_ControlTypePropertyId, &kind)
            .unwrap();
        let called = names.iter().map(|name| {
            let name = VARIANT::from(BSTR::from(*name));
            let named = automation
                .CreatePropertyCondition(UIA_NamePropertyId, &name)
                .unwrap();
            automation.CreateAndCondition(&named, &listed).unwrap()
        });
        let called: Vec<_> = called.collect();
        let root = automation.GetRootElement().unwrap();
        wait(&names.join(" or "), || {
            let mut each = called.iter();
            let found = each.find_map(|c| root.FindFirst(TreeScope_Descendants, c).ok())?;
            let at = found.CurrentBoundingRectangle().ok()?;
            // Its icon or the beginning of its name, not the end of a wide row.
            let x = at.left + (at.right - at.left).min(60) / 2;
            (at.right > at.left).then_some((x, i32::midpoint(at.top, at.bottom)))
        })
    }
}

/// What is said of a point, once it is this: a window takes a moment to show
/// all that is in it.
fn says(at: (i32, i32), wanted: &Below) {
    let until = Instant::now() + LIMIT;
    loop {
        let began = Instant::now();
        // On a thread of its own, as in a session.
        let is = std::thread::spawn(move || below(at.0, at.1))
            .join()
            .unwrap();
        let took = began.elapsed();
        if is == *wanted {
            eprintln!("{at:?}: {is:?} after {} ms", took.as_millis());
            assert!(took < Duration::from_secs(1), "nobody waits that long");
            return;
        }
        assert!(Instant::now() < until, "{at:?}: {is:?}, not {wanted:?}");
        put_terminals_away();
        sleep(Duration::from_millis(300));
    }
}

const TASK: &str = "OutpostBelowTest";

/// Where the system account is told what to look at, and tells what it saw.
fn told() -> PathBuf {
    PathBuf::from(std::env::var_os("ProgramData").unwrap()).join(TASK)
}

/// The same as `says` for the system account, which a device's helper is: it
/// starts one in the session of whoever is signed in, as the service does.
fn system_says(at: (i32, i32), wanted: &Below) {
    let wanted = format!("{wanted:?}");
    for _ in 0..2 {
        if system_said(at).0 == wanted {
            return;
        }
        put_terminals_away();
        sleep(Duration::from_secs(1));
    }
    let (said, all) = system_said(at);
    assert_eq!(said, wanted, "{all}");
}

/// What the system account says of a point, and all that its test wrote.
fn system_said(at: (i32, i32)) -> (String, String) {
    let _gone = Gone(told());
    let _ = fs::remove_dir_all(told());
    fs::create_dir(told()).unwrap();
    fs::write(told().join("at"), format!("{} {}", at.0, at.1)).unwrap();
    shell(&format!(
        "$a = New-ScheduledTaskAction -Execute '{}' -Argument '--exact the_system_account_starts_one --ignored'; \
         Register-ScheduledTask {TASK} -Action $a -User SYSTEM -RunLevel Highest -Force | Out-Null; \
         Start-ScheduledTask {TASK}",
        std::env::current_exe().unwrap().display()
    ));
    let until = Instant::now() + LIMIT * 2;
    while !told().join("done").exists() && Instant::now() < until {
        sleep(Duration::from_millis(100));
    }
    shell(&format!("Unregister-ScheduledTask {TASK} -Confirm:$false"));
    let read = |name| fs::read_to_string(told().join(name)).unwrap_or_default();
    eprintln!("the system account at {at:?}: {}", read("log"));
    (read("said"), read("done"))
}

#[test]
#[ignore = "run by the system account"]
fn the_system_account_starts_one() {
    let (theirs, _to) = io::pipe().unwrap();
    let (mut from, output) = io::pipe().unwrap();
    let session = service::os::console_session().unwrap();
    let looks = "--exact the_system_account_looks --ignored --nocapture";
    let program = Program {
        program: std::env::current_exe().unwrap(),
        arguments: looks.split(' ').map(Into::into).collect(),
        directory: told(),
        ..Program::default()
    };
    let _one = start_in_session(&program, session, theirs, output).unwrap();
    let mut all = String::new();
    from.read_to_string(&mut all).unwrap();
    fs::write(told().join("done"), all).unwrap();
}

#[test]
#[ignore = "run by the system account"]
fn the_system_account_looks() {
    let log = fs::File::create(told().join("log")).unwrap();
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .with_ansi(false)
        .with_writer(log)
        .init();
    let at = fs::read_to_string(told().join("at")).unwrap();
    let (x, y) = at.split_once(' ').unwrap();
    let is = below(x.parse().unwrap(), y.parse().unwrap());
    fs::write(told().join("said"), format!("{is:?}")).unwrap();
}

fn real(path: &Path) -> PathBuf {
    // Without the short names that a runner's folder for temporary files has.
    let path = fs::canonicalize(path).unwrap();
    path.to_str().unwrap().trim_start_matches(r"\\?\").into()
}

fn press(down: bool) -> Act {
    Act::Button {
        button: Button::Left,
        down,
    }
}

struct Gone(PathBuf);

impl Drop for Gone {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_drop_goes_where_explorer_says() {
    if std::env::var_os("OUTPOST_TEST_INPUT").is_none() {
        eprintln!("skipped: OUTPOST_TEST_INPUT is not set");
        return;
    }
    // Why it is nowhere is all there is to go by when this fails.
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .with_ansi(false)
        .with_writer(std::io::stderr)
        .init();
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let shown = real(dir.path()).join("Dropped here # 100% ü");
    fs::create_dir_all(shown.join("Reports")).unwrap();
    fs::write(shown.join("letter.txt"), "text").unwrap();
    let zip = format!(
        "Compress-Archive -LiteralPath '{0}\\letter.txt' -DestinationPath '{0}\\archive.zip'",
        shown.display()
    );
    shell(&zip);

    // Windows 11 may have its Start menu open, which a click beside it closes.
    let mut hands = input::by_hand();
    for act in [Act::Move { x: 150, y: 300 }, press(true), press(false)] {
        hands.act(act).unwrap();
        sleep(Duration::from_millis(50));
    }
    let minimize = "(New-Object -ComObject Shell.Application).MinimizeAll()";
    shell(minimize);
    let desktop = PathBuf::from(std::env::var("USERPROFILE").unwrap()).join("Desktop");
    let folder = Gone(desktop.join("Outpost drop test"));
    fs::create_dir_all(&folder.0).unwrap();
    says(
        item(&["Outpost drop test"]),
        &Below::Folder(folder.0.clone()),
    );
    // Every desktop has one, and it is no folder to put anything into.
    let bin = item(&["Recycle Bin"]);
    says(bin, &Below::Desktop(desktop.clone()));
    let bottom = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    says((600, bottom - 150), &Below::Desktop(desktop.clone()));
    system_says((600, bottom - 150), &Below::Desktop(desktop));
    says((300, bottom - 5), &Below::Nowhere);

    let title = shown.file_name().unwrap().to_str().unwrap();
    explorer(shown.to_str().unwrap(), title);
    let reports = item(&["Reports"]);
    says(reports, &Below::Folder(shown.join("Reports")));
    system_says(reports, &Below::Folder(shown.join("Reports")));
    let there = Below::Folder(shown.clone());
    // Below all of the items.
    says((700, 520), &there);
    system_says((700, 520), &there);
    // With or without its ending, as people have set it.
    says(item(&["archive.zip", "archive"]), &there);

    // Nothing in these is a folder on a drive.
    explorer("shell:MyComputerFolder", "This PC");
    says((700, 520), &Below::Nowhere);
    shell("(New-Object -ComObject Shell.Application).Windows() | ForEach-Object { $_.Quit() }");

    let mut notepad = Command::new("notepad.exe").spawn().unwrap();
    let pad = wait("Notepad", || unsafe {
        FindWindowW(w!("Notepad"), PCWSTR::null()).ok()
    });
    unsafe { SetWindowPos(pad, Some(HWND_TOPMOST), 40, 20, 900, 600, SWP_SHOWWINDOW) }.unwrap();
    says((400, 300), &Below::Nowhere);
    shell("Stop-Process -Name notepad -Force");
    notepad.wait().unwrap();
}
