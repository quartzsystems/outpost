// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Every key, before Windows does anything with it: a hook, on a thread that
//! does nothing else, since all typing on this computer waits for it.

use std::{
    cell::RefCell,
    ptr::null_mut,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    System::{SystemInformation::GetTickCount64, Threading::GetCurrentThreadId},
    UI::{
        Input::KeyboardAndMouse::{MAPVK_VK_TO_VSC_EX, MapVirtualKeyW, VK_PAUSE},
        WindowsAndMessaging::{
            CallNextHookEx, GetForegroundWindow, GetMessageW, HC_ACTION, KBDLLHOOKSTRUCT,
            LLKHF_EXTENDED, LLKHF_UP, MSG, PostThreadMessageW, SetTimer, SetWindowsHookExW,
            UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_QUIT, WM_TIMER,
        },
    },
};

use crate::{Display, Error, Held, Pressed};

/// The code of the Ctrl that Windows makes up before the right Alt, on
/// keyboards where that is AltGr. The device makes up its own.
const MADE_UP: u32 = 0x21d;
const NUM_LOCK: u16 = 0x45;
/// How often to look whether the window was left with keys held: when this
/// computer is locked, nothing says so.
const LOOK_EVERY_MS: u32 = 200;
/// A key that arrives in a window so long after Windows last asked about one
/// was not asked about.
const UNASKED: Duration = Duration::from_secs(2);

struct Hook {
    window: HWND,
    taken: Arc<AtomicBool>,
    /// When Windows last asked about a key, whose ever.
    asked: Arc<AtomicU64>,
    held: Held,
    tell: Box<dyn Fn(Pressed)>,
}

fn ticks() -> u64 {
    // SAFETY: takes nothing and returns a number.
    unsafe { GetTickCount64() }
}

impl Hook {
    /// Why the keyboard is not the device's, for the log.
    fn has_not(&self) -> Option<&'static str> {
        // SAFETY: takes nothing and returns a handle, which is only compared.
        if unsafe { GetForegroundWindow() } != self.window {
            Some("another window is in front")
        } else if self.taken.load(Ordering::Acquire) {
            None
        } else {
            Some("the viewer has not asked for it")
        }
    }

    /// Whether this computer is not to know about it. Which key it is goes to
    /// no log, ever: passwords come this way.
    fn key(&mut self, key: &KBDLLHOOKSTRUCT) -> bool {
        self.asked.store(ticks(), Ordering::Relaxed);
        let down = key.flags & LLKHF_UP == 0;
        // Those a device types that is this very computer would come around
        // again and again. Any other program's are as good as a keyboard's:
        // the screen's, or a password manager's.
        if key.dwExtraInfo == input::MARK {
            tracing::debug!(down, "a key is left alone: a session has typed it");
            return false;
        }
        if let Some(why) = self.has_not() {
            tracing::debug!(down, why, "a key is left to this computer");
            self.look();
            return false;
        }
        if key.scanCode == MADE_UP {
            return true;
        }
        let mut code = key.scanCode;
        let mut extended = key.flags & LLKHF_EXTENDED != 0;
        if code == 0 {
            // From a keyboard that is none.
            // SAFETY: takes numbers and returns one.
            code = unsafe { MapVirtualKeyW(key.vkCode, MAPVK_VK_TO_VSC_EX) };
            extended = code & 0xff00 == 0xe000;
        }
        #[allow(clippy::cast_possible_truncation)]
        let mut code = code as u16 & 0xff;
        // Windows has these two the other way around.
        if key.vkCode == u32::from(VK_PAUSE) {
            (code, extended) = (NUM_LOCK, true);
        } else if code == NUM_LOCK {
            extended = false;
        }
        if code == 0 {
            return false;
        }
        let Some(pressed) = self.held.key(code, extended, down, key.vkCode) else {
            tracing::debug!(down, "a key is left alone: it was pressed before");
            return false;
        };
        tracing::debug!(down, "a key is taken");
        if pressed == Pressed::Freed {
            self.taken.store(false, Ordering::Release);
        }
        (self.tell)(pressed);
        true
    }

    fn look(&mut self) {
        if self.held.any() && self.has_not().is_some() && self.held.leave() {
            (self.tell)(Pressed::Left);
        }
    }
}

thread_local! {
    static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
}

unsafe extern "system" fn each(code: i32, what: WPARAM, key: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for this code Windows passes a pointer to such a structure,
        // which is live until this returns.
        let key = unsafe { &*(key as *const KBDLLHOOKSTRUCT) };
        let ours = HOOK.with(|h| {
            h.try_borrow_mut()
                .is_ok_and(|mut h| h.as_mut().is_some_and(|h| h.key(key)))
        });
        if ours {
            return 1;
        }
    }
    // SAFETY: passes on what it was given.
    unsafe { CallNextHookEx(null_mut(), code, what, key) }
}

/// The keyboard, for one window. Nothing is taken until [`Keyboard::take`]
/// says so, and then only while the window is the one in front.
pub struct Keyboard {
    taken: Arc<AtomicBool>,
    asked: Arc<AtomicU64>,
    thread: u32,
    hook: Option<JoinHandle<()>>,
}

impl Keyboard {
    /// `window` is its handle. `tell` is called on the hook's thread and must
    /// return at once.
    pub fn new(
        _display: Display,
        window: isize,
        tell: impl Fn(Pressed) + Send + 'static,
    ) -> Result<Self, Error> {
        let taken = Arc::new(AtomicBool::new(false));
        let (say, said) = mpsc::channel();
        let asked = Arc::new(AtomicU64::new(ticks()));
        let (theirs, asks) = (taken.clone(), asked.clone());
        let hook = thread::spawn(move || {
            // SAFETY: `each` has the type such a hook has, and is part of this
            // program for as long as it runs.
            let hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(each), null_mut(), 0) };
            if hook.is_null() {
                let _ = say.send(Err(std::io::Error::last_os_error()));
                return;
            }
            HOOK.set(Some(Hook {
                window: window as HWND,
                taken: theirs,
                asked: asks,
                held: Held::default(),
                tell: Box::new(tell),
            }));
            // SAFETY: plain calls; the message is a live structure. Windows
            // calls the hook from within GetMessage.
            unsafe {
                SetTimer(null_mut(), 0, LOOK_EVERY_MS, None);
                let _ = say.send(Ok(GetCurrentThreadId()));
                let mut message = MSG::default();
                while GetMessageW(&raw mut message, null_mut(), 0, 0) > 0 {
                    if message.message == WM_TIMER {
                        HOOK.with_borrow_mut(|h| {
                            if let Some(h) = h {
                                h.look();
                            }
                        });
                    }
                }
                UnhookWindowsHookEx(hook);
            }
            HOOK.set(None);
        });
        let thread = said
            .recv()
            .map_err(|e| Error(e.to_string()))?
            .map_err(|e| Error(format!("the keyboard: {e}")))?;
        Ok(Self {
            taken,
            asked,
            thread,
            hook: Some(hook),
        })
    }

    /// Takes the keyboard, or gives it back.
    pub fn take(&self, taken: bool) {
        self.taken.store(taken, Ordering::Release);
    }

    pub fn taken(&self) -> bool {
        self.taken.load(Ordering::Acquire)
    }

    /// Whether a key that has just arrived in a window shows that there has to
    /// be another of these: Windows drops a hook that was too slow once, and says
    /// nothing. It asks about each key before it arrives anywhere.
    pub fn is_deaf(&self) -> bool {
        let silent = ticks().saturating_sub(self.asked.load(Ordering::Relaxed));
        Duration::from_millis(silent) > UNASKED
    }

    /// Why the system keeps some keys although they are taken.
    pub fn kept(&self) -> Option<&'static str> {
        None
    }
}

impl Drop for Keyboard {
    fn drop(&mut self) {
        // SAFETY: the thread has a message queue, since it said its number
        // after making one, and runs until it is told this.
        unsafe { PostThreadMessageW(self.thread, WM_QUIT, 0, 0) };
        if let Some(hook) = self.hook.take() {
            let _ = hook.join();
        }
    }
}
