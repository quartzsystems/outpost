// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! How much of the device this process uses.

use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Used {
    /// Processor time since it started, on all cores together.
    pub cpu: Duration,
    /// Memory that is its own, in bytes.
    pub memory: u64,
}

/// `None` where that is not known.
#[cfg(not(windows))]
pub fn now() -> Option<Used> {
    None
}

#[cfg(windows)]
#[allow(unsafe_code)]
pub fn now() -> Option<Used> {
    use std::mem::{size_of, zeroed};

    use windows_sys::Win32::{
        Foundation::FILETIME,
        System::{
            ProcessStatus::{
                K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
            },
            Threading::{GetCurrentProcess, GetProcessTimes},
        },
    };

    // SAFETY: all zeros is a valid value of each of these plain structures.
    let (mut times, mut memory): ([FILETIME; 4], PROCESS_MEMORY_COUNTERS_EX) =
        unsafe { (zeroed(), zeroed()) };
    let [created, exited, kernel, user] = &mut times;
    let size = u32::try_from(size_of::<PROCESS_MEMORY_COUNTERS_EX>()).ok()?;
    memory.cb = size;
    // SAFETY: the pseudo handle needs no closing; every out-pointer is to a
    // live variable of the type the call writes, the last of the size given.
    let ok = unsafe {
        GetProcessTimes(GetCurrentProcess(), created, exited, kernel, user) != 0
            && K32GetProcessMemoryInfo(
                GetCurrentProcess(),
                (&raw mut memory).cast::<PROCESS_MEMORY_COUNTERS>(),
                size,
            ) != 0
    };
    // In 100 nanoseconds.
    let whole = |t: &FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
    ok.then(|| Used {
        cpu: Duration::from_micros((whole(kernel) + whole(user)) / 10),
        memory: memory.PrivateUsage as u64,
    })
}

#[cfg(all(test, windows))]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn work_takes_time_and_memory() {
        let before = now().unwrap();
        let mut filled = vec![1u8; 32 << 20];
        while now().unwrap().cpu < before.cpu + Duration::from_millis(40) {
            filled.iter_mut().for_each(|b| *b = b.wrapping_mul(3));
        }
        assert!(now().unwrap().memory > before.memory + (20 << 20));
        assert!(filled[0] > 0);
    }
}
