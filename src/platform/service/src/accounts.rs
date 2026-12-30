// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The accounts that are the device's own, and what it shares.

#![allow(unsafe_code)]

use std::{collections::HashMap, ffi::c_void, ptr};

use windows_registry::LOCAL_MACHINE;
use windows_sys::Win32::{
    NetworkManagement::NetManagement::{
        FILTER_NORMAL_ACCOUNT, MAX_PREFERRED_LENGTH, NetApiBufferFree, NetUserEnum,
        UF_ACCOUNTDISABLE, UF_LOCKOUT, USER_INFO_2, USER_PRIV_ADMIN, USER_PRIV_GUEST,
    },
    Security::{
        ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, GetAce, GetSecurityDescriptorDacl, LookupAccountSidW,
        PSECURITY_DESCRIPTOR, PSID, SID_NAME_USE,
    },
    Storage::FileSystem::{
        NetShareEnum, SHARE_INFO_502, STYPE_DEVICE, STYPE_IPC, STYPE_MASK, STYPE_PRINTQ,
        STYPE_SPECIAL,
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Administrator,
    Standard,
    Guest,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub name: String,
    pub role: Role,
    pub enabled: bool,
    pub locked: bool,
}

/// A buffer that the network functions made.
struct Answer {
    at: *mut u8,
    entries: u32,
}

impl Drop for Answer {
    fn drop(&mut self) {
        if !self.at.is_null() {
            // SAFETY: the buffer came from such a function and is freed once.
            unsafe { NetApiBufferFree(self.at.cast()) };
        }
    }
}

/// # Safety
///
/// `units` is null or points to text that ends with a zero.
unsafe fn text(units: *const u16) -> String {
    if units.is_null() {
        return String::new();
    }
    // SAFETY: as the caller promises; nothing is read behind the zero.
    unsafe {
        let length = (0..).take_while(|i| *units.add(*i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(units, length))
    }
}

/// The local accounts. A domain controller has none: those there are the
/// domain's.
pub fn accounts() -> Option<Vec<Account>> {
    let product = LOCAL_MACHINE
        .open(r"SYSTEM\CurrentControlSet\Control\ProductOptions")
        .and_then(|k| k.get_string("ProductType"));
    if product.is_ok_and(|p| p == "LanmanNT") {
        return Some(Vec::new());
    }
    let mut answer = Answer {
        at: ptr::null_mut(),
        entries: 0,
    };
    let mut total = 0u32;
    // SAFETY: the out-pointers are to live variables of the types the call
    // writes; the server is this computer, and nothing is resumed.
    let failed = unsafe {
        NetUserEnum(
            ptr::null(),
            2,
            FILTER_NORMAL_ACCOUNT,
            &raw mut answer.at,
            MAX_PREFERRED_LENGTH,
            &raw mut answer.entries,
            &raw mut total,
            ptr::null_mut(),
        )
    } != 0;
    if failed || answer.at.is_null() {
        return None;
    }
    // SAFETY: on success there are `entries` of this type, for which the
    // buffer is aligned, and they stay until `answer` is dropped.
    let users = unsafe {
        std::slice::from_raw_parts(answer.at.cast::<USER_INFO_2>(), answer.entries as usize)
    };
    Some(
        users
            .iter()
            .map(|u| Account {
                // SAFETY: Windows' own text in the same buffer.
                name: unsafe { text(u.usri2_name) },
                role: match u.usri2_priv {
                    USER_PRIV_ADMIN => Role::Administrator,
                    USER_PRIV_GUEST => Role::Guest,
                    _ => Role::Standard,
                },
                enabled: u.usri2_flags & UF_ACCOUNTDISABLE == 0,
                locked: u.usri2_flags & UF_LOCKOUT != 0,
            })
            .collect(),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareKind {
    Folder,
    Printer,
    Device,
    /// Named pipes, over which programs talk to this computer.
    Ipc,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Share {
    pub name: String,
    pub caption: String,
    pub kind: ShareKind,
    /// Made by Windows for administrators.
    pub administrative: bool,
    pub path: String,
    /// Who may do what; `None` where it does not say.
    pub access: Option<Vec<Access>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Access {
    pub who: String,
    pub allowed: bool,
    pub mask: u32,
}

/// What the device shares. `None` if Windows does not tell, as when it is not
/// an administrator who asks.
pub fn shares() -> Option<Vec<Share>> {
    let mut answer = Answer {
        at: ptr::null_mut(),
        entries: 0,
    };
    let mut total = 0u32;
    // SAFETY: as in `accounts`.
    let failed = unsafe {
        NetShareEnum(
            ptr::null(),
            502,
            &raw mut answer.at,
            MAX_PREFERRED_LENGTH,
            &raw mut answer.entries,
            &raw mut total,
            ptr::null_mut(),
        )
    } != 0;
    if failed {
        return None;
    }
    if answer.at.is_null() {
        return Some(Vec::new());
    }
    // SAFETY: as in `accounts`.
    let shares = unsafe {
        std::slice::from_raw_parts(answer.at.cast::<SHARE_INFO_502>(), answer.entries as usize)
    };
    let mut names = HashMap::new();
    Some(
        shares
            .iter()
            .map(|s| {
                // SAFETY: Windows' own text in the same buffer.
                let (name, caption, path) = unsafe {
                    (
                        text(s.shi502_netname),
                        text(s.shi502_remark),
                        text(s.shi502_path),
                    )
                };
                Share {
                    name,
                    caption,
                    path,
                    kind: match s.shi502_type & STYPE_MASK {
                        STYPE_PRINTQ => ShareKind::Printer,
                        STYPE_DEVICE => ShareKind::Device,
                        STYPE_IPC => ShareKind::Ipc,
                        _ => ShareKind::Folder,
                    },
                    administrative: s.shi502_type & STYPE_SPECIAL != 0,
                    // SAFETY: null or a security descriptor in the same buffer.
                    access: unsafe { access(s.shi502_security_descriptor, &mut names) },
                }
            })
            .collect(),
    )
}

/// # Safety
///
/// `descriptor` is null or a valid security descriptor.
unsafe fn access(
    descriptor: PSECURITY_DESCRIPTOR,
    names: &mut HashMap<Vec<u8>, String>,
) -> Option<Vec<Access>> {
    /// What the first byte of an entry says.
    const ALLOWED: u8 = 0;
    const DENIED: u8 = 1;

    if descriptor.is_null() {
        return None;
    }
    let (mut present, mut list, mut by_default) = (0, ptr::null_mut::<ACL>(), 0);
    // SAFETY: the descriptor is valid, as the caller promises, and the
    // out-pointers are to live variables of the types the call writes.
    let read = unsafe {
        GetSecurityDescriptorDacl(
            descriptor,
            &raw mut present,
            &raw mut list,
            &raw mut by_default,
        )
    };
    if read == 0 || present == 0 || list.is_null() {
        return None;
    }
    // SAFETY: a list that a valid descriptor has is valid.
    let count = unsafe { (*list).AceCount };
    let mut found = Vec::new();
    for i in 0..u32::from(count) {
        let mut entry: *mut c_void = ptr::null_mut();
        // SAFETY: a valid list and a number below its count.
        if unsafe { GetAce(list, i, &raw mut entry) } == 0 || entry.is_null() {
            continue;
        }
        // SAFETY: every entry begins with this header.
        let kind = unsafe { (*entry.cast::<ACE_HEADER>()).AceType };
        if kind != ALLOWED && kind != DENIED {
            continue;
        }
        // SAFETY: these two kinds have the same layout: a mask, and the SID
        // from `SidStart` on.
        let (mask, sid) = unsafe {
            let entry = entry.cast::<ACCESS_ALLOWED_ACE>();
            ((*entry).Mask, (&raw mut (*entry).SidStart).cast::<u8>())
        };
        found.push(Access {
            // SAFETY: the SID of a valid entry.
            who: unsafe { name(sid, names) },
            allowed: kind == ALLOWED,
            mask,
        });
    }
    Some(found)
}

/// # Safety
///
/// `sid` points to a valid SID.
unsafe fn name(sid: *mut u8, known: &mut HashMap<Vec<u8>, String>) -> String {
    // SAFETY: a SID is a revision, a count, six bytes and as many numbers of
    // four bytes as the count says.
    let bytes = unsafe {
        let parts = usize::from(*sid.add(1));
        std::slice::from_raw_parts(sid, 8 + 4 * parts)
    };
    if let Some(name) = known.get(bytes) {
        return name.clone();
    }
    let (mut account, mut domain) = ([0u16; 257], [0u16; 257]);
    let (mut a, mut d) = (257u32, 257u32);
    let mut kind: SID_NAME_USE = 0;
    // SAFETY: a valid SID, and buffers as long as they are said to be.
    let found = unsafe {
        LookupAccountSidW(
            ptr::null(),
            sid.cast::<c_void>() as PSID,
            account.as_mut_ptr(),
            &raw mut a,
            domain.as_mut_ptr(),
            &raw mut d,
            &raw mut kind,
        )
    } != 0;
    let name = if found {
        String::from_utf16_lossy(&account[..(a as usize).min(256)])
    } else {
        // Whoever it was is gone, or their domain cannot be reached.
        let authority = bytes[2..8].iter().fold(0u64, |n, b| n << 8 | u64::from(*b));
        bytes[8..]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| u32::from_le_bytes(*p))
            .fold(format!("S-{}-{authority}", bytes[0]), |s, n| {
                format!("{s}-{n}")
            })
    };
    known.insert(bytes.to_vec(), name.clone());
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accounts_and_shares_are_read() {
        let accounts = accounts().unwrap();
        // Whoever runs this may be the domain's, but Windows always makes these.
        assert!(accounts.iter().any(|a| a.role == Role::Administrator));
        assert!(accounts.iter().all(|a| !a.name.is_empty()));
        // Only an administrator is told, as on CI.
        if crate::is_administrator() {
            let shares = shares().unwrap();
            let ipc = shares.iter().find(|s| s.name == "IPC$").unwrap();
            assert_eq!((ipc.kind, ipc.administrative), (ShareKind::Ipc, true));
        }
    }
}
