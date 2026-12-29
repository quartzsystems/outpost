// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Ctrl+Alt+Del, which no program may type: Windows has a call for it, for
//! services only, and only if a policy allows it.

#![allow(unsafe_code)]

use std::{io, ptr, sync::Mutex, thread::sleep, time::Duration};

use windows_sys::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
        System::Registry::{
            HKEY, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_DWORD, RRF_RT_REG_DWORD,
            RegCloseKey, RegDeleteValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW,
        },
    },
    core::{BOOL, w},
};

windows_link::link!("sas.dll" "system" fn SendSAS(as_user: BOOL));

/// What the policy "Disable or enable software Secure Attention Sequence"
/// says: 1 and 3 are for services.
const NAME: *const u16 = w!("SoftwareSASGeneration");
const SERVICES: u32 = 1;

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: it was opened, and is closed once.
        unsafe { RegCloseKey(self.0) };
    }
}

fn check(code: u32) -> io::Result<()> {
    if code == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code.cast_signed()))
    }
}

impl Key {
    fn open() -> io::Result<Self> {
        let mut key = ptr::null_mut();
        // SAFETY: the path ends with a zero, and the out-pointer is to a live
        // variable of the type the call writes.
        check(unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                w!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System"),
                0,
                KEY_QUERY_VALUE | KEY_SET_VALUE,
                &raw mut key,
            )
        })?;
        Ok(Self(key))
    }

    /// What the policy says, `None` when it says nothing.
    fn get(&self) -> io::Result<Option<u32>> {
        let (mut value, mut size) = (0u32, 4u32);
        // SAFETY: the key is open, the name ends with a zero, and the last two
        // point to a live number and its size.
        let code = unsafe {
            RegGetValueW(
                self.0,
                ptr::null(),
                NAME,
                RRF_RT_REG_DWORD,
                ptr::null_mut(),
                (&raw mut value).cast(),
                &raw mut size,
            )
        };
        if code == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        check(code).map(|()| Some(value))
    }

    fn set(&self, value: u32) -> io::Result<()> {
        // SAFETY: the key is open, the name ends with a zero, and the value is
        // a live number of the size given.
        check(unsafe { RegSetValueExW(self.0, NAME, 0, REG_DWORD, (&raw const value).cast(), 4) })
    }

    fn clear(&self) -> io::Result<()> {
        // SAFETY: the key is open and the name ends with a zero.
        check(unsafe { RegDeleteValueW(self.0, NAME) })
    }
}

/// Presses Ctrl+Alt+Del at the console. When the policy says nothing it is
/// allowed for the moment this takes; when it says no, that stands.
pub fn send() -> Result<(), String> {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|p| p.into_inner());
    let failed = |e: io::Error| format!("the policy for it cannot be changed: {e}");
    let key = Key::open().map_err(failed)?;
    let before = key.get().map_err(failed)?;
    match before {
        Some(1 | 3) => press(),
        Some(_) => return Err("a policy of this device forbids it".into()),
        None => {
            key.set(SERVICES).map_err(failed)?;
            press();
            // It is looked at while the call is under way elsewhere.
            sleep(Duration::from_millis(500));
            key.clear().map_err(failed)?;
        }
    }
    Ok(())
}

fn press() {
    // SAFETY: takes a number: 0, as a service and not as a user.
    unsafe { SendSAS(0) };
}
