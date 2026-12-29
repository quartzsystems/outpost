// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! H.264 through Media Foundation.

#![allow(unsafe_code)]

mod convert;
mod decode;
mod encode;

use std::sync::OnceLock;

use capture::Device;
use windows::{
    Win32::{
        Media::MediaFoundation::{
            IMFActivate, IMFAttributes, IMFDXGIDeviceManager, IMFTransform, MF_VERSION,
            MFCreateDXGIDeviceManager, MFMediaType_Video, MFSTARTUP_LITE, MFStartup,
            MFT_FRIENDLY_NAME_Attribute, MFT_MESSAGE_SET_D3D_MANAGER, MFT_REGISTER_TYPE_INFO,
            MFVideoFormat_H264, MFVideoFormat_NV12,
        },
        System::{
            Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree},
            LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
        },
    },
    core::{Interface, PWSTR, w},
};

pub use decode::decoder;
pub use encode::{encoder, encoders};

use crate::Error;

fn failed(what: &str) -> impl FnOnce(windows::core::Error) -> Error {
    move |e| Error(format!("{what}: {} ({:#010x})", e.message(), e.code().0))
}

fn nothing() -> Error {
    Error("Windows gave nothing".into())
}

/// Before anything else, on every thread that has to do with this.
fn start() -> Result<(), Error> {
    static STARTED: OnceLock<Result<(), Error>> = OnceLock::new();
    // SAFETY: plain calls. COM stays with the thread, as Media Foundation
    // does with the process.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    STARTED
        .get_or_init(|| {
            // Windows Server has it only once it was added, and the programs
            // that use this load it late, to start without it.
            // SAFETY: loads a library of Windows' own, from its own place.
            unsafe { LoadLibraryExW(w!("mfplat.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
                .map_err(|_| {
                    Error("Windows' Media Foundation is not installed on this system".into())
                })?;
            // SAFETY: as above.
            unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) }.map_err(failed("Media Foundation"))
        })
        .clone()
}

const NV12: MFT_REGISTER_TYPE_INFO = MFT_REGISTER_TYPE_INFO {
    guidMajorType: MFMediaType_Video,
    guidSubtype: MFVideoFormat_NV12,
};
const H264: MFT_REGISTER_TYPE_INFO = MFT_REGISTER_TYPE_INFO {
    guidMajorType: MFMediaType_Video,
    guidSubtype: MFVideoFormat_H264,
};

/// Takes over what an enumeration returned.
///
/// # Safety
///
/// `list` must point to `count` activation objects in memory of COM's, as
/// `MFTEnumEx` returns them, and not be used afterwards.
unsafe fn take(list: *mut Option<IMFActivate>, count: u32) -> Vec<IMFActivate> {
    if list.is_null() {
        return Vec::new();
    }
    // SAFETY: the caller vouches for the list; each is moved out once.
    unsafe {
        let all = (0..count as usize)
            .filter_map(|i| list.add(i).read())
            .collect();
        CoTaskMemFree(Some(list.cast()));
        all
    }
}

/// A codec's name, as its maker calls it.
fn name(activate: &IMFActivate) -> String {
    let (mut text, mut length) = (PWSTR::null(), 0);
    // SAFETY: both out-pointers are to live variables; the text is COM's
    // memory, which is given back once.
    unsafe {
        let got = activate.GetAllocatedString(
            &MFT_FRIENDLY_NAME_Attribute,
            &raw mut text,
            &raw mut length,
        );
        if got.is_err() || text.is_null() {
            return "a codec without a name".into();
        }
        let name = text.to_string().unwrap_or_default();
        CoTaskMemFree(Some(text.as_ptr().cast()));
        name
    }
}

/// Gives a codec the graphics adapter to work with.
fn share(transform: &IMFTransform, device: &Device) -> Result<IMFDXGIDeviceManager, Error> {
    let (mut token, mut manager) = (0, None);
    // SAFETY: the out-pointers are to live variables, and the interfaces are
    // alive. The codec takes the manager as a number and holds on to it.
    unsafe {
        MFCreateDXGIDeviceManager(&raw mut token, &raw mut manager)
            .map_err(failed("a device manager"))?;
        let manager = manager.ok_or_else(nothing)?;
        manager
            .ResetDevice(&device.device, token)
            .map_err(failed("a device manager"))?;
        transform
            .ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)
            .map_err(failed("the graphics adapter"))?;
        Ok(manager)
    }
}

fn set(attributes: &IMFAttributes, key: &windows::core::GUID, value: u32) -> Result<(), Error> {
    // SAFETY: a plain call on an interface that is alive.
    unsafe { attributes.SetUINT32(key, value) }.map_err(failed("an attribute"))
}

/// Two numbers in one, as sizes and rates are written.
fn pair(a: u32, b: u32) -> u64 {
    u64::from(a) << 32 | u64::from(b)
}
