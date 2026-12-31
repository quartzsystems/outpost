// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What only a call to Windows itself can tell.

#![allow(unsafe_code)]

use std::{
    ffi::OsString,
    fs::{File, OpenOptions},
    io,
    mem::offset_of,
    os::windows::{
        ffi::OsStringExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::PathBuf,
    ptr,
    time::Duration,
};

use windows_sys::Win32::{
    NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_ROW2, MIB_IF_TABLE2},
    Storage::{
        FileSystem::{BusTypeUsb, FILE_SHARE_READ, FILE_SHARE_WRITE, GetLogicalDrives},
        Vhd::{
            GET_VIRTUAL_DISK_INFO, GET_VIRTUAL_DISK_INFO_SIZE, GetVirtualDiskInformation,
            OPEN_VIRTUAL_DISK_FLAG_NONE, OPEN_VIRTUAL_DISK_PARAMETERS,
            OPEN_VIRTUAL_DISK_PARAMETERS_0, OPEN_VIRTUAL_DISK_PARAMETERS_0_1,
            OPEN_VIRTUAL_DISK_VERSION_2, OpenVirtualDisk, VIRTUAL_DISK_ACCESS_NONE,
            VIRTUAL_STORAGE_TYPE,
        },
    },
    System::{
        Com::CoTaskMemFree,
        IO::DeviceIoControl,
        Ioctl::{
            DEVICE_SEEK_PENALTY_DESCRIPTOR, DISK_GEOMETRY_EX, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX,
            IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, STORAGE_DEVICE_DESCRIPTOR,
            StorageDeviceProperty, StorageDeviceSeekPenaltyProperty,
        },
        RemoteDesktop::{
            WTS_CURRENT_SERVER_HANDLE, WTS_SESSION_INFOW, WTS_SESSIONSTATE_LOCK, WTSActive,
            WTSConnectSessionW, WTSDisconnectSession, WTSEnumerateSessionsW, WTSFreeMemory,
            WTSGetActiveConsoleSessionId, WTSINFOEXW, WTSQuerySessionInformationW,
            WTSQueryUserToken, WTSSessionInfoEx, WTSUserName,
        },
        SystemInformation::{GetPhysicallyInstalledSystemMemory, GetTickCount64},
    },
    UI::Shell::{FOLDERID_Desktop, SHGetKnownFolderPath},
};

/// The session that has the console. `None` while it changes hands.
pub fn console_session() -> Option<u32> {
    // SAFETY: takes nothing and returns a number.
    let session = unsafe { WTSGetActiveConsoleSessionId() };
    (session != u32::MAX).then_some(session)
}

/// The account name of the user signed in at the console, if there is one.
pub fn console_user() -> Option<String> {
    user_of(console_session()?)
}

/// A session of Windows: somebody's, or the one at the console.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub id: u32,
    pub user: Option<String>,
    /// Somebody sees it now, at the console or from afar.
    pub active: bool,
    pub console: bool,
}

/// Whether anybody is signed in, in whatever session, seen or not.
pub fn signed_in() -> bool {
    // Unknown: rather not take anybody's work.
    sessions().is_none_or(|all| all.iter().any(|s| s.user.is_some()))
}

/// Those somebody is signed in to, and the console's. `None` if Windows does
/// not say.
pub fn sessions() -> Option<Vec<Session>> {
    let console = console_session();
    let mut first: *mut WTS_SESSION_INFOW = ptr::null_mut();
    let mut count = 0u32;
    // SAFETY: both out-pointers are to live variables of the types the call
    // writes; it touches nothing else of ours.
    let ok = unsafe {
        WTSEnumerateSessionsW(
            WTS_CURRENT_SERVER_HANDLE,
            0,
            1,
            &raw mut first,
            &raw mut count,
        )
    };
    if ok == 0 || first.is_null() {
        return None;
    }
    // SAFETY: on success `first` points to `count` of them, which stay until
    // they are freed below.
    let sessions: Vec<(u32, bool)> = unsafe { std::slice::from_raw_parts(first, count as usize) }
        .iter()
        .map(|s| (s.SessionId, s.State == WTSActive))
        .collect();
    // SAFETY: `first` came from WTSEnumerateSessionsW, is freed once and not
    // used again.
    unsafe { WTSFreeMemory(first.cast()) };
    let sessions = sessions.into_iter().map(|(id, active)| Session {
        id,
        user: user_of(id),
        active,
        console: console == Some(id),
    });
    Some(sessions.filter(|s| s.user.is_some() || s.console).collect())
}

/// The desktop folder of a session's user. Only the system may ask; `None` if
/// nobody is signed in to it.
pub fn desktop_of(session: u32) -> Option<PathBuf> {
    let mut token = ptr::null_mut();
    // SAFETY: the out-pointer is to a live variable of the type it writes.
    if unsafe { WTSQueryUserToken(session, &raw mut token) } == 0 {
        return None;
    }
    // SAFETY: on success the token is ours to close, which this does once.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut path: *mut u16 = ptr::null_mut();
    // SAFETY: the id is a constant, the token is open, and the out-pointer is
    // to a live variable.
    let result =
        unsafe { SHGetKnownFolderPath(&FOLDERID_Desktop, 0, token.as_raw_handle(), &raw mut path) };
    let mut text = Vec::new();
    if result == 0 && !path.is_null() {
        // SAFETY: on success `path` is a text that ends with a 0, which is
        // where this stops.
        while let letter @ 1.. = unsafe { *path.add(text.len()) } {
            text.push(letter);
        }
    }
    // SAFETY: Windows wants this freed whether it worked or not; it is not
    // used again. Freeing nothing is allowed.
    unsafe { CoTaskMemFree(path.cast()) };
    let folder = PathBuf::from(OsString::from_wide(&text));
    folder.is_dir().then_some(folder)
}

/// The drives there are, as `C:\`.
pub fn drives() -> Vec<String> {
    // SAFETY: takes nothing and returns a number.
    let there = unsafe { GetLogicalDrives() };
    (b'A'..=b'Z')
        .enumerate()
        .filter(|(i, _)| there & (1 << i) != 0)
        .map(|(_, letter)| format!("{}:\\", char::from(letter)))
        .collect()
}

pub fn system_drive() -> PathBuf {
    let mut drive = std::env::var_os("SystemDrive").unwrap_or_else(|| "C:".into());
    drive.push("\\");
    drive.into()
}

/// Puts a session on the device's own screen; whoever had that is
/// disconnected and stays signed in. Only the system may do this.
pub fn to_console(session: u32) -> std::io::Result<()> {
    let console =
        console_session().ok_or_else(|| std::io::Error::other("nobody has the console"))?;
    let no_password = [0u16];
    // SAFETY: two numbers and an empty text that is alive; it waits until it
    // is done.
    if unsafe { WTSConnectSessionW(session, console, no_password.as_ptr(), 1) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// When Windows started, in seconds since 1970, by the clock as it is now.
pub fn started_at() -> u64 {
    let running = uptime().as_secs();
    let now = std::time::SystemTime::UNIX_EPOCH.elapsed();
    now.map_or(0, |n| n.as_secs()).saturating_sub(running)
}

/// Leaves a session running with nobody seeing it.
pub fn disconnect(session: u32) -> std::io::Result<()> {
    // SAFETY: takes numbers and waits until it is done.
    if unsafe { WTSDisconnectSession(WTS_CURRENT_SERVER_HANDLE, session, 1) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// The account name of a session's user, if it has one.
fn user_of(session: u32) -> Option<String> {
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

/// Whether the screen of somebody who is signed in to this session is locked.
pub fn is_locked(session: u32) -> bool {
    let mut about: *mut u16 = ptr::null_mut();
    let mut bytes = 0u32;
    // SAFETY: both out-pointers are to live variables of the types the call
    // writes; it touches nothing else of ours.
    let ok = unsafe {
        WTSQuerySessionInformationW(
            WTS_CURRENT_SERVER_HANDLE,
            session,
            WTSSessionInfoEx,
            &raw mut about,
            &raw mut bytes,
        )
    };
    if ok == 0 || about.is_null() {
        return false;
    }
    let mut flags = None;
    if bytes as usize >= size_of::<WTSINFOEXW>() {
        // SAFETY: on success this many bytes are there, which this structure
        // needs no more of; level 1 is the only one there is, and looked for.
        let said = unsafe { ptr::read_unaligned(about.cast::<WTSINFOEXW>()) };
        if said.Level == 1 {
            // SAFETY: that is what level 1 has, all of it numbers.
            flags = Some(unsafe { said.Data.WTSInfoExLevel1.SessionFlags });
        }
    }
    // SAFETY: it came from WTSQuerySessionInformationW, is freed once and not
    // used again.
    unsafe { WTSFreeMemory(about.cast()) };
    flags == Some(WTS_SESSIONSTATE_LOCK.cast_signed())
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
    /// "{" and "}" around its GUID.
    pub id: String,
    pub hardware_address: Vec<u8>,
    /// Bytes since it was started.
    pub received: u64,
    pub sent: u64,
}

fn text(units: &[u16]) -> String {
    let end = units.iter().position(|u| *u == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

/// What each physical network adapter is, as `read` sees it.
fn physical<T>(read: impl Fn(&MIB_IF_ROW2) -> T) -> Vec<T> {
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
        std::slice::from_raw_parts::<MIB_IF_ROW2>(first, count)
    };
    let adapters = rows
        .iter()
        .filter(|r| r.InterfaceAndOperStatusFlags._bitfield & (HARDWARE | FILTER) == HARDWARE)
        .map(read)
        .collect();
    // SAFETY: `table` came from GetIfTable2, is freed once, and nothing
    // borrowed from it is used again.
    unsafe { FreeMibTable(table.cast()) };
    adapters
}

/// The adapter's id, as the registry and the file system have it.
fn guid(r: &MIB_IF_ROW2) -> String {
    let g = r.InterfaceGuid;
    let last = u64::from_be_bytes(g.data4);
    format!(
        "{{{:08X}-{:04X}-{:04X}-{:04X}-{:012X}}}",
        g.data1,
        g.data2,
        g.data3,
        last >> 48,
        last & 0xffff_ffff_ffff
    )
}

/// The physical network adapters.
pub fn adapters() -> Vec<Adapter> {
    physical(|r| {
        let length = (r.PhysicalAddressLength as usize).min(r.PhysicalAddress.len());
        Adapter {
            name: text(&r.Alias),
            id: guid(r),
            hardware_address: r.PhysicalAddress[..length].to_vec(),
            received: r.InOctets,
            sent: r.OutOctets,
        }
    })
}

/// Whether the device is on a network now that it finds again by itself, with
/// nobody signed in: a wired one, or, if `wireless` is of use, a wireless one
/// that is known to the whole device.
pub fn has_lasting_network(wireless: bool) -> bool {
    /// As IANA numbers them.
    const ETHERNET: u32 = 6;
    const WIRELESS: u32 = 71;
    /// `IfOperStatusUp`.
    const UP: i32 = 1;

    let connected = physical(|r| {
        let id = guid(r);
        (r.OperStatus == UP).then_some((r.Type, id))
    });
    connected
        .into_iter()
        .flatten()
        .any(|(kind, id)| match kind {
            ETHERNET => true,
            WIRELESS => wireless && knows_network(&id),
            _ => false,
        })
}

/// Whether Windows connects this wireless adapter to some network by itself.
/// Networks that only one user knows are kept elsewhere.
fn knows_network(adapter: &str) -> bool {
    let data = std::env::var_os("ProgramData").unwrap_or_else(|| r"C:\ProgramData".into());
    let profiles = std::path::Path::new(&data)
        .join(r"Microsoft\Wlansvc\Profiles\Interfaces")
        .join(adapter);
    let Ok(profiles) = std::fs::read_dir(profiles) else {
        return false;
    };
    profiles
        .filter_map(Result::ok)
        .filter_map(|file| std::fs::read(file.path()).ok())
        .any(|text| {
            String::from_utf8_lossy(&text).contains("<connectionMode>auto</connectionMode>")
        })
}

/// The memory in the machine, a part of which Windows may not use.
pub fn installed_memory() -> Option<u64> {
    let mut kilobytes = 0u64;
    // SAFETY: the out-pointer is to a live variable of the type the call
    // writes.
    let ok = unsafe { GetPhysicallyInstalledSystemMemory(&raw mut kilobytes) } != 0;
    ok.then_some(kilobytes * 1024)
}

/// A disk that stays in the machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Disk {
    pub model: String,
    pub size_bytes: u64,
    /// `None` if it does not say.
    pub rotates: Option<bool>,
}

/// Asks a device's driver something, for the bytes of its answer.
fn ask(device: &File, question: u32, about: &[u8]) -> Option<Vec<u8>> {
    // In words, for an answer may need to begin at a multiple of 8.
    let mut answer = vec![0u64; 128];
    let mut length = 0u32;
    // SAFETY: the handle is open for as long as `device` is borrowed. Both
    // buffers are live, and their sizes in bytes are passed with them; the
    // call is synchronous and keeps neither.
    let ok = unsafe {
        DeviceIoControl(
            device.as_raw_handle(),
            question,
            about.as_ptr().cast(),
            u32::try_from(about.len()).ok()?,
            answer.as_mut_ptr().cast(),
            u32::try_from(size_of_val(&*answer)).ok()?,
            &raw mut length,
            ptr::null_mut(),
        )
    };
    let mut bytes: Vec<u8> = answer.iter().flat_map(|n| n.to_ne_bytes()).collect();
    bytes.truncate(usize::try_from(length).ok()?);
    (ok != 0).then_some(bytes)
}

/// The number at `offset` of an answer.
fn number_at(answer: &[u8], offset: usize) -> Option<u32> {
    let bytes = answer.get(offset..)?.first_chunk()?;
    Some(u32::from_ne_bytes(*bytes))
}

fn disk(number: u32) -> Option<Disk> {
    // Without any access, which is enough to ask what it is.
    let device = OpenOptions::new()
        .access_mode(0)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(format!(r"\\.\PhysicalDrive{number}"))
        .ok()?;
    let property = |id: i32| {
        // PropertyId, QueryType, AdditionalParameters and its padding.
        let mut query = [0u8; 12];
        query[..4].copy_from_slice(&id.to_le_bytes());
        query[4..8].copy_from_slice(&PropertyStandardQuery.to_le_bytes());
        ask(&device, IOCTL_STORAGE_QUERY_PROPERTY, &query)
    };
    let about = property(StorageDeviceProperty)?;
    let field = |offset| number_at(&about, offset);
    let removable = *about.get(offset_of!(STORAGE_DEVICE_DESCRIPTOR, RemovableMedia))? != 0;
    let bus = field(offset_of!(STORAGE_DEVICE_DESCRIPTOR, BusType))?;
    if removable || i64::from(bus) == i64::from(BusTypeUsb) {
        return None;
    }
    let text = |offset| -> Option<String> {
        let at = usize::try_from(field(offset)?).ok().filter(|o| *o > 0)?;
        let text = about.get(at..)?;
        let end = text.iter().position(|b| *b == 0).unwrap_or(text.len());
        Some(String::from_utf8_lossy(&text[..end]).trim().to_owned())
    };
    let vendor = text(offset_of!(STORAGE_DEVICE_DESCRIPTOR, VendorIdOffset)).unwrap_or_default();
    let product = text(offset_of!(STORAGE_DEVICE_DESCRIPTOR, ProductIdOffset)).unwrap_or_default();
    let geometry = ask(&device, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, &[])?;
    let size = geometry.get(offset_of!(DISK_GEOMETRY_EX, DiskSize)..)?;
    let rotates = property(StorageDeviceSeekPenaltyProperty).and_then(|a| {
        let at = offset_of!(DEVICE_SEEK_PENALTY_DESCRIPTOR, IncursSeekPenalty);
        a.get(at).map(|b| *b != 0)
    });
    Some(Disk {
        // Many name the maker in both, or a bus instead of it.
        model: if vendor.is_empty() || product.starts_with(&vendor) || vendor == "NVMe" {
            product
        } else {
            format!("{vendor} {product}")
        },
        size_bytes: u64::from_ne_bytes(*size.first_chunk()?),
        rotates,
    })
}

/// The disks, but for those that come and go.
pub fn disks() -> Vec<Disk> {
    // Their numbers may have gaps.
    (0..64).filter_map(disk).collect()
}

/// How large the disk in a file of a virtual machine's is for it, also while
/// it runs. An error for what is no such file.
pub fn virtual_disk_size(file: &str) -> io::Result<u64> {
    let path: Vec<u16> = file.encode_utf16().chain([0]).collect();
    // Windows finds out itself what kind of file it is.
    let kind = VIRTUAL_STORAGE_TYPE::default();
    // Only this way is a disk opened that a running machine has: nothing of
    // it is read or written. No rights may be asked for with it.
    let only_info = OPEN_VIRTUAL_DISK_PARAMETERS {
        Version: OPEN_VIRTUAL_DISK_VERSION_2,
        Anonymous: OPEN_VIRTUAL_DISK_PARAMETERS_0 {
            Version2: OPEN_VIRTUAL_DISK_PARAMETERS_0_1 {
                GetInfoOnly: 1,
                ReadOnly: 1,
                ..Default::default()
            },
        },
    };
    let mut handle = ptr::null_mut();
    // SAFETY: `kind`, `only_info` and the null-terminated `path` outlive the
    // call, and `handle` is there to be written.
    let error = unsafe {
        OpenVirtualDisk(
            &raw const kind,
            path.as_ptr(),
            VIRTUAL_DISK_ACCESS_NONE,
            OPEN_VIRTUAL_DISK_FLAG_NONE,
            &raw const only_info,
            &raw mut handle,
        )
    };
    if error != 0 {
        return Err(io::Error::from_raw_os_error(error.cast_signed()));
    }
    // SAFETY: just opened, and nobody else has it.
    let disk = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut about = GET_VIRTUAL_DISK_INFO {
        Version: GET_VIRTUAL_DISK_INFO_SIZE,
        ..Default::default()
    };
    let mut size = u32::try_from(size_of_val(&about)).map_err(io::Error::other)?;
    // SAFETY: an open disk, and a buffer of the size that is given with it.
    let error = unsafe {
        GetVirtualDiskInformation(
            disk.as_raw_handle(),
            &raw mut size,
            &raw mut about,
            ptr::null_mut(),
        )
    };
    if error != 0 {
        return Err(io::Error::from_raw_os_error(error.cast_signed()));
    }
    // SAFETY: that is what `Version` asked for, and plain numbers.
    Ok(unsafe { about.Anonymous.Size.VirtualSize })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn a_virtual_disk_tells_its_size() {
        const SIZE: u64 = 4 << 20;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("disk.vhd");
        // A disk of fixed size: what is on it, and one block about it.
        let mut footer = [0u8; 512];
        footer[..8].copy_from_slice(b"conectix");
        footer[11] = 2;
        footer[13] = 1;
        footer[16..24].fill(0xff);
        footer[40..48].copy_from_slice(&SIZE.to_be_bytes());
        footer[48..56].copy_from_slice(&SIZE.to_be_bytes());
        // 120 cylinders, 4 heads and 17 sectors, about.
        footer[56..60].copy_from_slice(&[0, 120, 4, 17]);
        footer[63] = 2;
        footer[68..84].fill(7);
        let sum = !footer.iter().map(|b| u32::from(*b)).sum::<u32>();
        footer[64..68].copy_from_slice(&sum.to_be_bytes());
        let mut disk = vec![0; usize::try_from(SIZE).unwrap()];
        disk.extend_from_slice(&footer);
        std::fs::write(&file, disk).unwrap();
        assert_eq!(virtual_disk_size(file.to_str().unwrap()).unwrap(), SIZE);
        let other = dir.path().join("disk.txt");
        std::fs::write(&other, "no disk").unwrap();
        assert!(virtual_disk_size(other.to_str().unwrap()).is_err());
    }

    #[test]
    fn adapters_are_real_ones() {
        let adapters = adapters();
        println!("{adapters:#?}");
        for a in adapters {
            assert!(!a.name.is_empty() && !a.name.contains("Loopback"));
        }
    }

    #[test]
    fn disks_and_memory_are_found() {
        let disks = disks();
        println!("{disks:#?}");
        assert!(disks.iter().all(|d| d.size_bytes > 1 << 20));
        assert!(installed_memory().is_none_or(|m| m >= 1 << 28));
    }

    #[test]
    fn the_system_has_been_up_for_a_while() {
        assert!(uptime() > Duration::from_secs(1));
        // Whoever it is, it is not nonsense.
        assert!(console_user().is_none_or(|u| !u.contains('\0')));
    }
}
