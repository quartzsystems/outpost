// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What is plugged in or paired: the device manager's list.

#![allow(unsafe_code)]

use std::ptr;

use windows_sys::{
    Win32::{
        Devices::{
            DeviceAndDriverInstallation::{
                CM_GETIDLIST_FILTER_PRESENT, CM_Get_DevNode_PropertyW, CM_Get_Device_ID_List_SizeW,
                CM_Get_Device_ID_ListW, CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CR_SUCCESS,
            },
            Properties::{
                DEVPKEY_Device_BusReportedDeviceDesc, DEVPKEY_Device_Class,
                DEVPKEY_Device_ContainerId, DEVPKEY_Device_DeviceDesc, DEVPKEY_Device_FriendlyName,
                DEVPKEY_Device_InLocalMachineContainer, DEVPROP_TYPE_BOOLEAN, DEVPROP_TYPE_GUID,
                DEVPROP_TYPE_STRING,
            },
        },
        Foundation::DEVPROPKEY,
    },
    core::GUID,
};

/// One entry of the list. A thing people would call one device has several,
/// which share a container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    /// Such as `USB\VID_046D&PID_C52B\5&1A2B3C`.
    pub id: String,
    /// Such as "Keyboard", in no other language.
    pub class: String,
    /// What the driver calls it.
    pub description: String,
    /// What it is called where it has a name of its own, or empty.
    pub name: String,
    /// What the device says it is, or empty.
    pub says: String,
    pub container: [u8; 16],
}

/// Everything that is present and not a part of the computer itself.
pub fn attached() -> Vec<Node> {
    ids().into_iter().filter_map(node).collect()
}

fn ids() -> Vec<String> {
    let mut length = 0u32;
    // SAFETY: the out-pointer is to a live variable, and no filter is given.
    let sized = unsafe {
        CM_Get_Device_ID_List_SizeW(&raw mut length, ptr::null(), CM_GETIDLIST_FILTER_PRESENT)
    };
    if sized != CR_SUCCESS || length == 0 {
        return Vec::new();
    }
    // A few may be plugged in meanwhile.
    let room = length.saturating_add(4096);
    let mut buffer = vec![0u16; room as usize];
    // SAFETY: the buffer has `room` elements.
    let listed = unsafe {
        CM_Get_Device_ID_ListW(
            ptr::null(),
            buffer.as_mut_ptr(),
            room,
            CM_GETIDLIST_FILTER_PRESENT,
        )
    };
    if listed != CR_SUCCESS {
        return Vec::new();
    }
    buffer
        .split(|u| *u == 0)
        .take_while(|id| !id.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}

fn node(id: String) -> Option<Node> {
    let wide: Vec<u16> = id.encode_utf16().chain([0]).collect();
    let mut at = 0u32;
    // SAFETY: the out-pointer is to a live variable, and `wide` ends with a
    // zero and outlives the call.
    let found = unsafe { CM_Locate_DevNodeW(&raw mut at, wide.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) };
    if found != CR_SUCCESS {
        return None;
    }
    let inside = property(
        at,
        &DEVPKEY_Device_InLocalMachineContainer,
        DEVPROP_TYPE_BOOLEAN,
    )?;
    if inside.first() != Some(&0) {
        return None;
    }
    let container = property(at, &DEVPKEY_Device_ContainerId, DEVPROP_TYPE_GUID)?;
    let text = |key| {
        let bytes = property(at, key, DEVPROP_TYPE_STRING).unwrap_or_default();
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_ne_bytes(*b))
            .take_while(|u| *u != 0)
            .collect();
        String::from_utf16_lossy(&units)
    };
    Some(Node {
        class: text(&DEVPKEY_Device_Class),
        description: text(&DEVPKEY_Device_DeviceDesc),
        name: text(&DEVPKEY_Device_FriendlyName),
        says: text(&DEVPKEY_Device_BusReportedDeviceDesc),
        container: container.try_into().ok()?,
        id,
    })
}

/// `None` if it is not set, or not of this kind.
fn property(node: u32, key: &DEVPROPKEY, kind: u32) -> Option<Vec<u8>> {
    let mut buffer = vec![0u8; 1024.max(size_of::<GUID>())];
    let mut size = u32::try_from(buffer.len()).ok()?;
    let mut found = 0u32;
    // SAFETY: the buffer has `size` bytes, and the other pointers are to live
    // variables of the types the call reads and writes.
    let read = unsafe {
        CM_Get_DevNode_PropertyW(
            node,
            key,
            &raw mut found,
            buffer.as_mut_ptr(),
            &raw mut size,
            0,
        )
    };
    if read != CR_SUCCESS || found != kind {
        return None;
    }
    buffer.truncate(size as usize);
    Some(buffer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_can_be_read() {
        assert!(!ids().is_empty());
        for n in attached() {
            assert!(!n.id.is_empty() && !n.id.starts_with("ACPI"), "{n:?}");
        }
    }
}
