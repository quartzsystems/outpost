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
#[cfg(not(any(windows, target_os = "linux")))]
pub fn now() -> Option<Used> {
    None
}

#[cfg(target_os = "linux")]
pub fn now() -> Option<Used> {
    let read = |name: &str| std::fs::read_to_string(format!("/proc/self/{name}")).ok();
    used(&read("stat")?, &read("status")?)
}

/// Reads what Linux says of a process.
#[cfg(target_os = "linux")]
fn used(stat: &str, status: &str) -> Option<Used> {
    // To programs it always counts in hundredths of a second.
    const TICK: Duration = Duration::from_millis(10);
    // Its name may have anything in it, brackets too.
    let mut after = stat.rsplit_once(')')?.1.split_ascii_whitespace().skip(11);
    let mut ticks = || after.next()?.parse::<u32>().ok();
    let (user, kernel) = (ticks()?, ticks()?);
    let kilobytes = |name: &str| {
        let line = status.lines().find_map(|l| l.strip_prefix(name))?;
        line.split_ascii_whitespace().nth(1)?.parse::<u64>().ok()
    };
    Some(Used {
        cpu: TICK * user.checked_add(kernel)?,
        memory: (kilobytes("RssAnon")? + kilobytes("VmSwap").unwrap_or(0)) * 1024,
    })
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn it_is_read_whatever_the_name() {
        let stat = "7 (a) b (c) S 1 7 7 0 -1 4194304 1 0 0 0 25 5 0 0 20 0 1 0 99 1 1";
        let status = "Name:\ta\nRssAnon:\t    2048 kB\nRssFile:\t 9 kB\nVmSwap:\t   1 kB\n";
        let used = used(stat, status).unwrap();
        assert_eq!(used.cpu, Duration::from_millis(300));
        assert_eq!(used.memory, 2049 * 1024);
        assert!(now().unwrap().memory > 0);
    }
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
