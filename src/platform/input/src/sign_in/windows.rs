// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! UI Automation: what programs say about what they show.
//!
//! On a thread of its own, on the desktop that has the input: a program that
//! does not answer holds up nothing but that.

#![allow(unsafe_code)]

use std::{
    path::Path,
    sync::mpsc::{Receiver, Sender, channel},
    thread::{self, sleep},
    time::Duration,
};

use windows::{
    Win32::{
        Foundation::{CloseHandle, HWND},
        System::{
            Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx},
            Threading::{
                OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW,
            },
            Variant::VARIANT,
        },
        UI::{
            Accessibility::{
                CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationCondition,
                IUIAutomationElement, IUIAutomationValuePattern, TreeScope_Descendants,
                TreeScope_Subtree, UIA_ControlTypePropertyId, UIA_DocumentControlTypeId,
                UIA_EditControlTypeId, UIA_IsEnabledPropertyId, UIA_IsKeyboardFocusablePropertyId,
                UIA_IsOffscreenPropertyId, UIA_IsPasswordPropertyId, UIA_PROPERTY_ID,
                UIA_ValuePatternId,
            },
            WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
        },
    },
    core::{Interface, PWSTR, Result},
};

use super::{Field, Prompt, Prompts};
use crate::Error;

/// For an answer to a question; the programs themselves have less.
const ANSWERS_WITHIN: Duration = Duration::from_secs(4);
const PROGRAMS_WITHIN_MS: u32 = 1_500;
const FOCUSED_WITHIN: Duration = Duration::from_millis(1500);
/// It has to stay there for so long: a click that the program has yet to take
/// moves it away again.
const STAYS: Duration = Duration::from_millis(100);
/// The name is looked for this far around the password.
const AROUND: usize = 6;

enum Ask {
    Look,
    Focus(Field),
    Name,
}

enum Answer {
    Is(Prompt),
    Done,
    Name(Option<String>),
}

pub struct Screen {
    ask: Sender<Ask>,
    answers: Receiver<std::result::Result<Answer, String>>,
}

impl Screen {
    pub fn new() -> Self {
        let (ask, asked) = channel();
        let (answer, answers) = channel();
        thread::spawn(move || {
            let mut looker = Looker::new();
            for ask in asked {
                let done = match &mut looker {
                    Ok(l) => match ask {
                        Ask::Look => l.look().map(Answer::Is),
                        Ask::Focus(field) => l.focus(field).map(|()| Answer::Done),
                        Ask::Name => l.text().map(Answer::Name).map_err(|e| e.to_string()),
                    },
                    Err(e) => Err(e.clone()),
                };
                if answer.send(done).is_err() {
                    return;
                }
            }
        });
        Self { ask, answers }
    }

    fn ask(&mut self, ask: Ask) -> std::result::Result<Answer, Error> {
        let gone = || Error("the screen cannot be looked at".into());
        self.ask.send(ask).map_err(|_| gone())?;
        match self.answers.recv_timeout(ANSWERS_WITHIN) {
            Ok(done) => done.map_err(Error),
            Err(_) => {
                // What it says later is no answer to what is asked next.
                *self = Self::new();
                Err(gone())
            }
        }
    }
}

impl Prompts for Screen {
    fn look(&mut self) -> std::result::Result<Prompt, Error> {
        match self.ask(Ask::Look)? {
            Answer::Is(prompt) => Ok(prompt),
            _ => Ok(Prompt::Unknown),
        }
    }

    fn focus(&mut self, field: Field) -> std::result::Result<(), Error> {
        self.ask(Ask::Focus(field)).map(|_| ())
    }

    fn name(&mut self) -> std::result::Result<Option<String>, Error> {
        match self.ask(Ask::Name)? {
            Answer::Name(name) => Ok(name),
            _ => Ok(None),
        }
    }
}

struct Looker {
    automation: IUIAutomation,
    name: Option<IUIAutomationElement>,
    password: Option<IUIAutomationElement>,
}

/// The program a window is of, in small letters.
fn program_of(window: HWND) -> String {
    let mut id = 0;
    let mut path = [0u16; 1024];
    let mut size = 1024;
    // SAFETY: the window is only a number to these, and one that is gone has
    // no process; the handle is closed once, and the buffer as large as said.
    unsafe {
        GetWindowThreadProcessId(window, Some(&raw mut id));
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id) else {
            return String::new();
        };
        let named = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &raw mut size,
        );
        let _ = CloseHandle(process);
        if named.is_err() {
            return String::new();
        }
    }
    let path = String::from_utf16_lossy(&path[..size as usize]);
    let name = Path::new(&path).file_name().unwrap_or_default();
    name.to_string_lossy().to_lowercase()
}

impl Looker {
    fn new() -> std::result::Result<Self, String> {
        service::desktop::follow().map_err(|e| e.to_string())?;
        let made = || -> Result<IUIAutomation> {
            // SAFETY: this thread is ours and has nothing of COM yet. It is
            // not taken back: the thread ends with what it made.
            unsafe {
                CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
                let automation: IUIAutomation =
                    CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
                if let Ok(newer) = automation.cast::<IUIAutomation2>() {
                    newer.SetConnectionTimeout(PROGRAMS_WITHIN_MS)?;
                    newer.SetTransactionTimeout(PROGRAMS_WITHIN_MS)?;
                }
                Ok(automation)
            }
        };
        Ok(Self {
            automation: made().map_err(|e| e.to_string())?,
            name: None,
            password: None,
        })
    }

    /// All of these are so.
    fn all(&self, wanted: &[(UIA_PROPERTY_ID, VARIANT)]) -> Result<IUIAutomationCondition> {
        // SAFETY: calls of a living object with values that outlive them.
        unsafe {
            let mut all = self.automation.CreateTrueCondition()?;
            for (property, value) in wanted {
                let one = self.automation.CreatePropertyCondition(*property, value)?;
                all = self.automation.CreateAndCondition(&all, &one)?;
            }
            Ok(all)
        }
    }

    /// Where something can be typed that is a password, or is not.
    fn fields(&self, password: bool) -> Result<IUIAutomationCondition> {
        let mut wanted = vec![
            (UIA_IsPasswordPropertyId, password.into()),
            (UIA_IsEnabledPropertyId, true.into()),
            (UIA_IsKeyboardFocusablePropertyId, true.into()),
            (UIA_IsOffscreenPropertyId, false.into()),
        ];
        if !password {
            wanted.push((UIA_ControlTypePropertyId, UIA_EditControlTypeId.0.into()));
        }
        self.all(&wanted)
    }

    fn look(&mut self) -> std::result::Result<Prompt, String> {
        // It may have moved to another desktop since.
        service::desktop::follow().map_err(|e| e.to_string())?;
        self.find().map_err(|e| e.to_string())
    }

    fn find(&mut self) -> Result<Prompt> {
        (self.name, self.password) = (None, None);
        // SAFETY: takes nothing and gives a number.
        let front = unsafe { GetForegroundWindow() };
        let program = program_of(front);
        let at_sign_in = program == "logonui.exe";
        // SAFETY: calls of living objects; a window that is gone is an error.
        let found = unsafe {
            let root = if front.is_invalid() {
                self.automation.GetRootElement()
            } else {
                self.automation.ElementFromHandle(front)
            }?;
            let all = root.FindAll(TreeScope_Subtree, &self.fields(true)?)?;
            let mut found = None;
            for i in 0..all.Length()? {
                let one = all.GetElement(i)?;
                let focused = one.CurrentHasKeyboardFocus()?.as_bool();
                if found.is_none() || focused {
                    found = Some(one);
                }
            }
            found
        };
        let Some(password) = found else {
            return Ok(match program.as_str() {
                "logonui.exe" => Prompt::Covered,
                "consent.exe" => Prompt::Permission,
                _ => Prompt::Unknown,
            });
        };
        self.name = self.name_beside(&password)?;
        self.password = Some(password);
        Ok(Prompt::Asks {
            name: self.name.is_some(),
            at_sign_in,
        })
    }

    /// The place for the name is the nearest one, before the password. Not one
    /// outside of a page: that would be where its address is.
    fn name_beside(&self, password: &IUIAutomationElement) -> Result<Option<IUIAutomationElement>> {
        // SAFETY: calls of living objects.
        unsafe {
            let (names, passwords) = (self.fields(false)?, self.fields(true)?);
            let either = self.automation.CreateOrCondition(&names, &passwords)?;
            let walker = self.automation.ControlViewWalker()?;
            let mut around = password.clone();
            for _ in 0..AROUND {
                // Above the topmost there is none, which is said as an error.
                let Ok(above) = walker.GetParentElement(&around) else {
                    break;
                };
                around = above;
                let all = around.FindAll(TreeScope_Descendants, &either)?;
                let mut before = None;
                for i in 0..all.Length()? {
                    let one = all.GetElement(i)?;
                    if self.automation.CompareElements(&one, password)?.as_bool() {
                        break;
                    }
                    let is_name = !one.CurrentIsPassword()?.as_bool();
                    before = is_name.then_some(one).or(before);
                }
                if before.is_some() {
                    return Ok(before);
                }
                if around.CurrentControlType()? == UIA_DocumentControlTypeId {
                    break;
                }
            }
            Ok(None)
        }
    }

    /// What is in the place for the name, if it is one that says so.
    fn text(&self) -> Result<Option<String>> {
        let Some(name) = &self.name else {
            return Ok(None);
        };
        // SAFETY: calls of living objects.
        unsafe {
            let value = match name.GetCurrentPattern(UIA_ValuePatternId) {
                Ok(value) => value,
                // It has none, which is not a failure to answer.
                Err(e) if e == windows::core::Error::empty() => return Ok(None),
                Err(e) => return Err(e),
            };
            let value = value.cast::<IUIAutomationValuePattern>()?;
            Ok(Some(value.CurrentValue()?.to_string()))
        }
    }

    fn focus(&mut self, field: Field) -> std::result::Result<(), String> {
        let element = match field {
            Field::Name => &self.name,
            Field::Password => &self.password,
        };
        let element = element.as_ref().ok_or("there is no such place")?;
        let mut left = FOCUSED_WITHIN;
        loop {
            // SAFETY: a call of a living object.
            let has = || unsafe { element.CurrentHasKeyboardFocus() }.map(|h| h.as_bool());
            // SAFETY: as above. It may have it and refuse to be given it.
            let _ = unsafe { element.SetFocus() };
            if has().map_err(|e| e.to_string())? {
                sleep(STAYS);
                if has().map_err(|e| e.to_string())? {
                    return Ok(());
                }
                left = left.saturating_sub(STAYS);
            }
            if left.is_zero() {
                return Err("the place for it cannot be typed into".into());
            }
            let step = Duration::from_millis(50);
            sleep(step);
            left = left.saturating_sub(step);
        }
    }
}
