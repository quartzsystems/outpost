// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What only a call to Windows itself can tell.

#![allow(unsafe_code)]

use std::{ptr, time::Duration};

use windows_sys::Win32::{
    NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2},
    System::{
        RemoteDesktop::{
            WTS_CURRENT_SERVER_HANDLE, WTSFreeMemory, WTSGetActiveConsoleSessionId,
            WTSQuerySessionInformationW, WTSUserName,
        },
        SystemInformation::GetTickCount64,
    },
};

/// The account name of the user signed in at the console, if there is one.
pub fn console_user() -> Option<String> {
    // SAFETY: takes nothing and returns a number.
    let session = unsafe { WTSGetActiveConsoleSessionId() };
    if session == u32::MAX {
        return None;
    }
    let mut text: *mut u16 = ptr::null_mut();
    let mut bytes = 0u32;
    // SAFETY: both out-pointers are to live variables of the types the call
    // writes; it touches nothing else of ours.
    let ok = unsafe {
        WTSQuerySessionInformationW(
            WTS_CURRENT_SERVER_HANDLE,
            session,
            WTSUserName,
            &raw mut text,
            &raw mut bytes,
        )
    };
    if ok == 0 || text.is_null() {
        return None;
    }
    // The size counts the terminating zero.
    let units = (bytes as usize / 2).saturating_sub(1);
    // SAFETY: on success `text` points to `bytes` bytes of UTF-16 that stay
    // until they are freed below, and `units` is no more than those.
    let name = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, units) });
    // SAFETY: `text` came from WTSQuerySessionInformationW, is freed once and
    // not used again.
    unsafe { WTSFreeMemory(text.cast()) };
    Some(name).filter(|n| !n.is_empty())
}

/// How long ago the system started.
pub fn uptime() -> Duration {
    // SAFETY: takes nothing and returns a number.
    Duration::from_millis(unsafe { GetTickCount64() })
}

/// A network adapter that is a piece of hardware, as Windows sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adapter {
    /// Such as "Ethernet".
    pub name: String,
    pub hardware_address: Vec<u8>,
    /// Bytes since it was started.
    pub received: u64,
    pub sent: u64,
}

fn text(units: &[u16]) -> String {
    let end = units.iter().position(|u| *u == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

/// The physical network adapters.
pub fn adapters() -> Vec<Adapter> {
    /// Loopback, and the layers Windows puts over an adapter.
    const HARDWARE: u8 = 1;
    const FILTER: u8 = 2;

    let mut table: *mut MIB_IF_TABLE2 = ptr::null_mut();
    // SAFETY: the out-pointer is to a live variable of the type the call
    // writes.
    let failed = unsafe { GetIfTable2(&raw mut table) } != 0;
    if failed || table.is_null() {
        return Vec::new();
    }
    // SAFETY: on success `table` points to a header followed by
    // `NumEntries` rows, which stay until they are freed below. The pointer
    // to the rows is made from the one to the whole table.
    let rows = unsafe {
        let first = (&raw const (*table).Table).cast();
        let count = (*table).NumEntries as usize;
        std::slice::from_raw_parts::<windows_sys::Win32::NetworkManagement::IpHelper::MIB_IF_ROW2>(
            first, count,
        )
    };
    let adapters = rows
        .iter()
        .filter(|r| r.InterfaceAndOperStatusFlags._bitfield & (HARDWARE | FILTER) == HARDWARE)
        .map(|r| {
            let length = (r.PhysicalAddressLength as usize).min(r.PhysicalAddress.len());
            Adapter {
                name: text(&r.Alias),
                hardware_address: r.PhysicalAddress[..length].to_vec(),
                received: r.InOctets,
                sent: r.OutOctets,
            }
        })
        .collect();
    // SAFETY: `table` came from GetIfTable2, is freed once, and nothing
    // borrowed from it is used again.
    unsafe { FreeMibTable(table.cast()) };
    adapters
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adapters_are_real_ones() {
        let adapters = adapters();
        println!("{adapters:#?}");
        for a in adapters {
            assert!(!a.name.is_empty() && !a.name.contains("Loopback"));
        }
    }

    #[test]
    fn the_system_has_been_up_for_a_while() {
        assert!(uptime() > Duration::from_secs(1));
        // Whoever it is, it is not nonsense.
        assert!(console_user().is_none_or(|u| !u.contains('\0')));
    }
}
