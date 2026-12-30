// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Keeps the device's own input out where Windows' block does not: it stops
//! what comes from a mouse, but not from every laptop's touchpad.
//!
//! A thread of its own sees every movement and every key before Windows does
//! anything with it, and drops what this session has not made. The same
//! thread notices when Windows' block is over, as after Ctrl+Alt+Del. There is
//! no question to ask Windows for that, and blocking again to see whether it
//! works would be more than a question. So it now and then lets go of a key
//! that no keyboard has: while another thread blocks the input, Windows does
//! not take that, and says so. Once it takes it, the block is gone.

#![allow(unsafe_code)]

use std::{
    cell::RefCell,
    io,
    ptr::null_mut,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
};

use service::desktop;
use windows_sys::Win32::{
    Foundation::{LPARAM, LRESULT, WPARAM},
    System::Threading::{
        GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
    },
    UI::{
        Input::KeyboardAndMouse::{
            INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
        },
        WindowsAndMessaging::{
            CallNextHookEx, GetMessageW, HC_ACTION, HHOOK, HOOKPROC, KBDLLHOOKSTRUCT, MSG,
            MSLLHOOKSTRUCT, PostThreadMessageW, SetTimer, SetWindowsHookExW, UnhookWindowsHookEx,
            WH_KEYBOARD_LL, WH_MOUSE_LL, WM_QUIT, WM_TIMER,
        },
    },
};

use crate::{Error, MARK};

/// What the key that no keyboard has carries with it.
const PROBE: usize = MARK + 1;
/// And its name, which Windows keeps free.
const NO_KEY: u16 = 0xff;
/// Windows takes a hook away without a word if it was slow a few times, so
/// that others take its place after so many looks.
const ANEW_EVERY: u32 = 50;
/// How often it is looked whether the block still holds, and whether another
/// desktop has the input.
const LOOK_EVERY_MS: u32 = 100;

#[derive(Default)]
struct Shared {
    /// Windows' own block is on, so that it can be missed.
    armed: AtomicBool,
    /// And it is over.
    lifted: AtomicBool,
    /// How much of the device's own input came by here.
    stopped: AtomicU64,
}

thread_local! {
    static SHARED: RefCell<Option<Arc<Shared>>> = const { RefCell::new(None) };
}

/// Whether what carries this is dropped.
fn drops(mark: usize) -> bool {
    if mark == MARK {
        return false;
    }
    SHARED.with(|s| {
        let Ok(shared) = s.try_borrow() else {
            return true;
        };
        if let Some(shared) = &*shared {
            // Windows shows even what it does not take.
            if mark != PROBE {
                shared.stopped.fetch_add(1, Ordering::Relaxed);
            }
        }
        true
    })
}

unsafe extern "system" fn key(code: i32, what: WPARAM, key: LPARAM) -> LRESULT {
    // SAFETY: for this code Windows passes a pointer to such a structure, which
    // is live until this returns.
    if code == HC_ACTION as i32 && drops(unsafe { (*(key as *const KBDLLHOOKSTRUCT)).dwExtraInfo })
    {
        return 1;
    }
    // SAFETY: passes on what it was given.
    unsafe { CallNextHookEx(null_mut(), code, what, key) }
}

unsafe extern "system" fn mouse(code: i32, what: WPARAM, moved: LPARAM) -> LRESULT {
    // SAFETY: as above, with the mouse's structure.
    if code == HC_ACTION as i32 && drops(unsafe { (*(moved as *const MSLLHOOKSTRUCT)).dwExtraInfo })
    {
        return 1;
    }
    // SAFETY: as above.
    unsafe { CallNextHookEx(null_mut(), code, what, moved) }
}

/// Both hooks, on the desktop this thread is on.
struct Hooks([HHOOK; 2]);

impl Hooks {
    fn new() -> io::Result<Self> {
        let hook = |which, each: HOOKPROC| {
            // SAFETY: the function has the type such a hook has, and is part of
            // this program for as long as it runs.
            let hook = unsafe { SetWindowsHookExW(which, each, null_mut(), 0) };
            if hook.is_null() {
                Err(io::Error::last_os_error())
            } else {
                Ok(hook)
            }
        };
        let mut hooks = Self([hook(WH_KEYBOARD_LL, Some(key))?, null_mut()]);
        hooks.0[1] = hook(WH_MOUSE_LL, Some(mouse))?;
        Ok(hooks)
    }
}

impl Drop for Hooks {
    fn drop(&mut self) {
        for hook in self.0.into_iter().filter(|h| !h.is_null()) {
            // SAFETY: it was set by this thread, and is taken away once.
            unsafe { UnhookWindowsHookEx(hook) };
        }
    }
}

/// Lets go of a key that nobody has pressed and no keyboard has. Whether
/// Windows takes it, which it does unless another thread blocks the input.
fn probe() -> bool {
    let ki = KEYBDINPUT {
        wVk: NO_KEY,
        wScan: 0,
        dwFlags: KEYEVENTF_KEYUP,
        time: 0,
        dwExtraInfo: PROBE,
    };
    let input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki },
    };
    sends(&input)
}

fn sends(input: &INPUT) -> bool {
    let size = i32::try_from(size_of::<INPUT>()).unwrap_or(0);
    // SAFETY: one live structure of that size.
    unsafe { SendInput(1, input, size) == 1 }
}

/// Drops all input that is not this session's, for as long as it is there.
pub struct Guard {
    shared: Arc<Shared>,
    thread: u32,
    works: Option<JoinHandle<()>>,
}

impl Guard {
    pub fn new() -> Result<Self, Error> {
        let shared = Arc::new(Shared::default());
        let theirs = shared.clone();
        let (say, said) = mpsc::channel();
        let works = thread::spawn(move || keep(&theirs, &say));
        let begun = said
            .recv()
            .map_err(|e| Error(e.to_string()))
            .and_then(|b| b.map_err(|e| Error(format!("Windows lets nobody watch it: {e}"))));
        Ok(Self {
            shared,
            thread: begun?,
            works: Some(works),
        })
    }

    /// Windows' own block is on from now on, and is looked after.
    pub fn arm(&self) {
        self.shared.armed.store(true, Ordering::Release);
    }

    /// Windows' own block is over, and so is this.
    pub fn is_lifted(&self) -> bool {
        self.shared.lifted.load(Ordering::Acquire)
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        // SAFETY: takes numbers. The thread has a queue, since it said its
        // number after making one; if it has ended, this does nothing.
        unsafe { PostThreadMessageW(self.thread, WM_QUIT, 0, 0) };
        if let Some(works) = self.works.take() {
            let _ = works.join();
        }
    }
}

fn keep(shared: &Arc<Shared>, say: &mpsc::Sender<io::Result<u32>>) {
    let _ = desktop::follow();
    SHARED.set(Some(shared.clone()));
    let mut hooks = match Hooks::new() {
        Ok(hooks) => Some(hooks),
        Err(e) => {
            let _ = say.send(Err(e));
            return;
        }
    };
    // SAFETY: plain calls; everything on this computer that is typed or pointed
    // at waits for this thread.
    unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
        SetTimer(null_mut(), 0, LOOK_EVERY_MS, None);
        let _ = say.send(Ok(GetCurrentThreadId()));
    }
    let mut message = MSG::default();
    let (mut told, mut looks) = (false, 0);
    // SAFETY: the message is a live structure. Windows calls the hooks from
    // within this.
    while unsafe { GetMessageW(&raw mut message, null_mut(), 0, 0) } > 0 {
        if message.message != WM_TIMER {
            continue;
        }
        // Hooks see one desktop only, and a thread that has some stays there.
        if hooks.is_none() || desktop::has_moved().unwrap_or(false) {
            drop(hooks.take());
            let _ = desktop::follow();
            hooks = Hooks::new().ok();
        }
        looks += 1;
        if looks % ANEW_EVERY == 0 {
            // The ones before go only when these are there.
            hooks = Hooks::new().ok().or(hooks);
        }
        if shared.armed.load(Ordering::Acquire) && probe() {
            shared.lifted.store(true, Ordering::Release);
            break;
        }
        if !told && shared.stopped.load(Ordering::Relaxed) > 0 {
            told = true;
            tracing::info!("somebody uses this device's own keyboard or mouse: it is stopped");
        }
    }
    drop(hooks);
    let stopped = shared.stopped.load(Ordering::Relaxed);
    let lifted = shared.lifted.load(Ordering::Acquire);
    tracing::info!(
        stopped,
        lifted,
        "this device's own input is not blocked any more"
    );
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::print_stderr)]

    use std::time::Duration;

    use windows_sys::Win32::{
        Foundation::POINT,
        UI::{
            Input::KeyboardAndMouse::{
                BlockInput, INPUT_MOUSE, MOUSEEVENTF_MOVE, MOUSEINPUT, VIRTUAL_KEY,
            },
            WindowsAndMessaging::GetCursorPos,
        },
    };

    use super::*;
    use crate::{Act, Input};

    fn cursor() -> (i32, i32) {
        let mut at = POINT::default();
        // SAFETY: a pointer to a live variable.
        assert_ne!(unsafe { GetCursorPos(&raw mut at) }, 0);
        (at.x, at.y)
    }

    fn moves(mut hands: Box<dyn Input + Send>, x: i32) -> bool {
        hands.act(Act::Move { x, y: 200 }).unwrap();
        thread::sleep(Duration::from_millis(30));
        cursor() == (x, 200)
    }

    fn key(flags: u32) -> INPUT {
        let ki = KEYBDINPUT {
            wVk: VIRTUAL_KEY::from(NO_KEY),
            dwFlags: flags,
            ..KEYBDINPUT::default()
        };
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 { ki },
        }
    }

    /// What the look is built on: whether Windows takes what another thread
    /// sends. What the hooks see of it is only said, for whoever changes this.
    #[test]
    fn windows_takes_nothing_from_others_while_it_blocks() {
        if std::env::var_os("OUTPOST_TEST_INPUT").is_none() {
            eprintln!("skipped: OUTPOST_TEST_INPUT is not set");
            return;
        }
        let guard = Guard::new().unwrap();
        let seen = || {
            thread::sleep(Duration::from_millis(30));
            guard.shared.stopped.load(Ordering::Relaxed)
        };
        for blocked in [false, true, false] {
            // SAFETY: takes a yes or no. Off when it is off is no success.
            unsafe { BlockInput(i32::from(blocked)) };
            let mi = MOUSEINPUT {
                dx: 1,
                dwFlags: MOUSEEVENTF_MOVE,
                ..MOUSEINPUT::default()
            };
            let moves = INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 { mi },
            };
            for (what, input) in [
                ("pressed", key(0)),
                ("let go", key(KEYEVENTF_KEYUP)),
                ("moved", moves),
            ] {
                let before = seen();
                let taken = thread::scope(|s| s.spawn(|| sends(&input)).join().unwrap());
                let seen = seen() - before;
                eprintln!("blocked: {blocked}, {what}: taken {taken}, seen {seen} times");
            }
            let looks: Vec<bool> = thread::scope(|s| {
                s.spawn(|| (0..20).map(|_| probe()).collect())
                    .join()
                    .unwrap()
            });
            assert!(looks.iter().all(|taken| *taken != blocked), "{looks:?}");
        }
    }

    /// As where Windows' own block stops nothing: that is not on here. Takes the
    /// mouse, so it is for CI's runners.
    #[test]
    fn it_stops_what_windows_lets_through_and_nothing_of_the_session() {
        if std::env::var_os("OUTPOST_TEST_INPUT").is_none() {
            eprintln!("skipped: OUTPOST_TEST_INPUT is not set");
            return;
        }
        assert!(moves(crate::by_hand(), 210));
        let guard = Guard::new().unwrap();
        assert!(!moves(crate::by_hand(), 220), "somebody at the device");
        assert!(moves(crate::open(), 230), "the technician");
        assert!(!moves(crate::by_hand(), 240));
        assert!(guard.shared.stopped.load(Ordering::Relaxed) >= 2);
        assert!(!guard.is_lifted(), "there was nothing to lift");
        drop(guard);
        assert!(moves(crate::by_hand(), 250), "it is given back");
    }
}
