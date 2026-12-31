// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What programs say about what they show, to people who cannot see it. It needs
//! the same to be allowed as the mouse and the keyboard.

use std::{
    path::PathBuf,
    ptr::{NonNull, null},
};

use objc2_application_services::{AXError, AXUIElement};
use objc2_core_foundation::{
    CFArray, CFBoolean, CFRetained, CFString, CFType, CFURL, kCFBooleanTrue,
};

use crate::Error;

/// Nobody waits longer for a program that does not answer, in seconds.
const PATIENCE: f32 = 1.0;

/// Something on the screen.
#[derive(Clone)]
pub struct Element(CFRetained<AXUIElement>);

impl Element {
    pub fn system() -> Self {
        // SAFETY: needs nothing; a program that does not answer is not waited for
        // for long.
        unsafe {
            let all = AXUIElement::new_system_wide();
            all.set_messaging_timeout(PATIENCE);
            Self(all)
        }
    }

    /// What is at a point of the desktop.
    #[allow(clippy::cast_possible_truncation)]
    pub fn at(x: f64, y: f64) -> Option<Self> {
        let mut found = null();
        // SAFETY: a live element, and a place for the one found, which is ours to
        // give back.
        unsafe {
            let done = Self::system().0.copy_element_at_position(
                x as f32,
                y as f32,
                NonNull::from(&mut found),
            );
            let found = NonNull::new(found.cast_mut()).filter(|_| done == AXError::Success)?;
            Some(Self(CFRetained::from_raw(found)))
        }
    }

    fn value(&self, name: &str) -> Option<CFRetained<CFType>> {
        self.answer(name).ok()?
    }

    /// Its text, if it has any; fails if the program does not answer.
    pub fn answered_text(&self, name: &str) -> Result<Option<String>, Error> {
        let value = self.answer(name)?;
        let text = value.and_then(|v| v.downcast::<CFString>().ok());
        Ok(text.map(|t| t.to_string()))
    }

    fn answer(&self, name: &str) -> Result<Option<CFRetained<CFType>>, Error> {
        let mut value = null();
        // SAFETY: a live element, and a place for the value, which is ours to give
        // back.
        unsafe {
            let done = self
                .0
                .copy_attribute_value(&CFString::from_str(name), NonNull::from(&mut value));
            if done == AXError::CannotComplete {
                return Err(Error("the program does not answer".into()));
            }
            let value = NonNull::new(value.cast_mut()).filter(|_| done == AXError::Success);
            Ok(value.map(|v| CFRetained::from_raw(v)))
        }
    }

    pub fn text(&self, name: &str) -> Option<String> {
        let text = self.value(name)?.downcast::<CFString>().ok()?;
        Some(text.to_string())
    }

    pub fn is(&self, name: &str) -> bool {
        let value = self
            .value(name)
            .and_then(|v| v.downcast::<CFBoolean>().ok());
        value.is_some_and(|v| v.as_bool())
    }

    /// A file or folder, which some say as an address and some as its text.
    pub fn file(&self, name: &str) -> Option<PathBuf> {
        let url = match self.value(name)?.downcast::<CFURL>() {
            Ok(url) => url,
            Err(text) => {
                let text = text.downcast::<CFString>().ok()?;
                CFURL::from_string(None, &text, None)?
            }
        };
        url.to_file_path()
    }

    pub fn element(&self, name: &str) -> Option<Self> {
        self.value(name)?.downcast().ok().map(Self)
    }

    /// What it consists of.
    pub fn parts(&self) -> Vec<Self> {
        let parts = self.value("AXChildren");
        let Some(parts) = parts.and_then(|v| v.downcast::<CFArray>().ok()) else {
            return Vec::new();
        };
        // SAFETY: an array of the system's has objects, whatever they are.
        let parts = unsafe { CFRetained::cast_unchecked::<CFArray<CFType>>(parts) };
        let parts = parts.iter().filter_map(|p| p.downcast().ok());
        parts.map(Self).collect()
    }

    /// The process that shows it.
    pub fn process(&self) -> Option<i32> {
        let mut process = 0;
        // SAFETY: a live element, and a place for a number.
        let done = unsafe { self.0.pid(NonNull::from(&mut process)) };
        (done == AXError::Success).then_some(process)
    }

    /// Has it take what is typed.
    pub fn focus(&self) -> bool {
        // SAFETY: a name of the system's, which is there for good.
        let Some(yes) = (unsafe { kCFBooleanTrue }) else {
            return false;
        };
        let focused = CFString::from_static_str("AXFocused");
        // SAFETY: a live element with a value as that attribute has it.
        let done = unsafe { self.0.set_attribute_value(&focused, yes) };
        done == AXError::Success && self.is("AXFocused")
    }
}
