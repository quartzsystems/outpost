// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Windows' own protection of data at rest: what is sealed can only be opened
//! by the same account of the same computer, and only by whoever says what it
//! was bound to.

#![allow(unsafe_code)]

use std::{io, ptr::null};

use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
};

fn blob(bytes: &[u8]) -> io::Result<CRYPT_INTEGER_BLOB> {
    Ok(CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(bytes.len()).map_err(|_| io::ErrorKind::InvalidInput)?,
        // Only read, though the type does not say so.
        pbData: bytes.as_ptr().cast_mut(),
    })
}

/// Copies what Windows made, and gives its memory back, emptied.
fn take(made: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    if made.pbData.is_null() {
        return Vec::new();
    }
    // SAFETY: Windows says that so many bytes are there, and they are ours
    // until they are given back, which is done once.
    unsafe {
        let there = std::slice::from_raw_parts_mut(made.pbData, made.cbData as usize);
        let copy = there.to_vec();
        for byte in there {
            std::ptr::write_volatile(byte, 0);
        }
        LocalFree(made.pbData.cast());
        copy
    }
}

pub fn seal(what: &[u8], bound_to: &[u8]) -> io::Result<Vec<u8>> {
    let (what, bound_to) = (blob(what)?, blob(bound_to)?);
    let mut made = CRYPT_INTEGER_BLOB::default();
    // SAFETY: the blobs say how large the live slices are, and the last one is
    // written.
    let ok = unsafe {
        CryptProtectData(
            &raw const what,
            null(),
            &raw const bound_to,
            null(),
            null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &raw mut made,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(take(made))
}

pub fn open(sealed: &[u8], bound_to: &[u8]) -> io::Result<Vec<u8>> {
    let (sealed, bound_to) = (blob(sealed)?, blob(bound_to)?);
    let mut made = CRYPT_INTEGER_BLOB::default();
    // SAFETY: as above.
    let ok = unsafe {
        CryptUnprotectData(
            &raw const sealed,
            std::ptr::null_mut(),
            &raw const bound_to,
            null(),
            null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &raw mut made,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(take(made))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn only_whoever_it_is_bound_to_opens_it() {
        let sealed = seal(b"a password", b"anna").unwrap();
        assert!(!sealed.windows(10).any(|w| w == b"a password"));
        assert_eq!(open(&sealed, b"anna").unwrap(), b"a password");
        assert!(open(&sealed, b"ben").is_err());
        let mut changed = sealed;
        *changed.last_mut().unwrap() ^= 1;
        assert!(open(&changed, b"anna").is_err());
    }
}
