// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The desktops of a Mac: that of whoever is signed in, and the login window.
//!
//! A service may not start anything in them that sees the screen: only launchd
//! does, by a definition of its own. What it starts there comes to the service
//! by itself, over a socket, and here is who it is.

#![allow(unsafe_code)]

use std::{
    ffi::CStr,
    fs, io, mem,
    os::{
        fd::AsRawFd as _,
        unix::{
            ffi::OsStrExt as _,
            fs::{MetadataExt as _, PermissionsExt as _},
            net::UnixStream,
        },
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    ptr,
};

use crate::{Error, tool};

const LABEL: &str = "systems.quartz.outpost.remote-desktop";
const DEFINITION: &str =
    include_str!("../../../packaging/agents/systems.quartz.outpost.remote-desktop.plist");
/// Where it waits for what launchd starts in the desktops. Only root can put
/// something there.
pub const SOCKET: &str = "/var/run/outpost-remote-agent.sock";

const KEYCHAIN: &str = "/Library/Keychains/System.keychain";

fn definition_file() -> PathBuf {
    Path::new("/Library/LaunchAgents").join(format!("{LABEL}.plist"))
}

/// Who is signed in to a desktop, by the numbers of their accounts.
pub fn people() -> Vec<u32> {
    // Each has a Dock, of whoever it is.
    let all = tool("ps", &["-axo", "uid=,comm="]).unwrap_or_default();
    let of = |line: &str| {
        let (uid, program) = line.trim().split_once(' ')?;
        let is_dock = program.trim().ends_with("/Dock.app/Contents/MacOS/Dock");
        is_dock.then(|| uid.parse().ok())?
    };
    all.lines().filter_map(of).collect()
}

/// The domains of launchd's that belong to desktops somebody is signed in at.
fn signed_in() -> Vec<String> {
    let all = people().into_iter();
    all.map(|uid| format!("gui/{uid}")).collect()
}

/// Has launchd start the agent's helper in every desktop, in those there are now
/// too. Does nothing if it does so already.
pub fn install() -> Result<(), Error> {
    let file = definition_file();
    if fs::read_to_string(&file).is_ok_and(|text| text == DEFINITION) {
        return Ok(());
    }
    remove()?;
    fs::write(&file, DEFINITION)?;
    // launchd refuses a definition others may write.
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644))?;
    let path = file.display().to_string();
    for domain in signed_in() {
        tool("launchctl", &["bootstrap", &domain, &path])?;
    }
    // The login window has it at the latest when it is there the next time.
    let _ = tool("launchctl", &["load", "-S", "LoginWindow", &path]);
    Ok(())
}

/// Ends those helpers, and starts none any more.
pub fn remove() -> Result<(), Error> {
    let file = definition_file();
    if !file.exists() {
        return Ok(());
    }
    for domain in signed_in() {
        let _ = tool("launchctl", &["bootout", &format!("{domain}/{LABEL}")]);
    }
    let path = file.display().to_string();
    let _ = tool("launchctl", &["unload", "-S", "LoginWindow", &path]);
    let _ = fs::remove_file(SOCKET);
    Ok(fs::remove_file(file)?)
}

/// The first number of macOS' version.
pub fn version() -> u32 {
    let said = tool("sw_vers", &["-productVersion"]).unwrap_or_default();
    let first = said.trim().split('.').next();
    first.and_then(|n| n.parse().ok()).unwrap_or(0)
}

/// Whose desktop the screen shows: 0 is the login window's.
pub fn at_console() -> io::Result<u32> {
    // The login window gives it to whoever that is.
    Ok(fs::metadata("/dev/console")?.uid())
}

/// Whether the screen of whoever is at the console is locked. Only the system's
/// own list of devices tells that to a program outside of their session.
pub fn is_locked() -> bool {
    let asked = std::process::Command::new("/usr/sbin/ioreg")
        .args(["-n", "Root", "-d1"])
        .stdin(std::process::Stdio::null())
        .output();
    asked.is_ok_and(|said| {
        let said = String::from_utf8_lossy(&said.stdout);
        said.contains("\"IOConsoleLocked\" = Yes")
    })
}

/// An account of this Mac.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub name: String,
    pub home: PathBuf,
}

pub fn account(uid: u32) -> Option<Account> {
    let mut buffer = vec![0; 16 * 1024];
    let mut found = ptr::null_mut();
    // SAFETY: zeros are a valid `passwd`: numbers and null pointers.
    let mut entry: libc::passwd = unsafe { mem::zeroed() };
    // SAFETY: all of it is live, and the buffer is as long as is said.
    let failed = unsafe {
        libc::getpwuid_r(
            uid,
            &raw mut entry,
            buffer.as_mut_ptr(),
            buffer.len(),
            &raw mut found,
        )
    };
    if failed != 0 || found.is_null() {
        return None;
    }
    // SAFETY: it was found, so that both are texts within the buffer.
    let (name, home) = unsafe { (CStr::from_ptr(entry.pw_name), CStr::from_ptr(entry.pw_dir)) };
    Some(Account {
        name: name.to_string_lossy().into_owned(),
        home: PathBuf::from(std::ffi::OsStr::from_bytes(home.to_bytes())),
    })
}

/// The process at the other end of a socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    pub uid: u32,
    pub process: i32,
    pub program: PathBuf,
}

/// Who is at the other end.
pub fn peer(stream: &UnixStream) -> io::Result<Peer> {
    let socket = stream.as_raw_fd();
    let (mut uid, mut group) = (0, 0);
    // SAFETY: the socket is open, and both are written before it returns.
    if unsafe { libc::getpeereid(socket, &raw mut uid, &raw mut group) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let mut process: libc::pid_t = 0;
    let mut size = libc::socklen_t::try_from(size_of_val(&process)).map_err(io::Error::other)?;
    // SAFETY: as above, and the size is the number's.
    let failed = unsafe {
        libc::getsockopt(
            socket,
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            (&raw mut process).cast(),
            &raw mut size,
        )
    };
    if failed != 0 {
        return Err(io::Error::last_os_error());
    }
    let mut path = vec![0_u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let room = u32::try_from(path.len()).map_err(io::Error::other)?;
    // SAFETY: the buffer is as long as is said.
    let length = unsafe { libc::proc_pidpath(process, path.as_mut_ptr().cast(), room) };
    let length = usize::try_from(length).unwrap_or(0);
    if length == 0 {
        return Err(io::Error::last_os_error());
    }
    path.truncate(length);
    Ok(Peer {
        uid,
        process,
        program: PathBuf::from(std::ffi::OsStr::from_bytes(&path)),
    })
}

/// Ends a process at once.
pub fn kill(process: i32) {
    if process > 1 {
        // SAFETY: it only takes numbers, and this one is of a single process.
        unsafe { libc::kill(process, libc::SIGKILL) };
    }
}

/// Restarts the Mac in a moment.
pub fn restart() -> io::Result<()> {
    // It outlives this service, which the restart ends.
    Command::new("/bin/sh")
        .args(["-c", "sleep 3; exec /sbin/shutdown -r now"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
}

/// Whether FileVault keeps this Mac from starting until somebody has signed in
/// at its own keyboard.
pub fn waits_when_it_starts() -> bool {
    tool("fdesetup", &["status"]).is_ok_and(|said| said.contains("FileVault is On"))
}

/// The disks there are, as paths.
pub fn volumes() -> Vec<String> {
    let all = fs::read_dir("/Volumes").into_iter().flatten().flatten();
    // The one the system is on is a link there.
    let others = all.filter(|v| v.file_type().is_ok_and(|t| t.is_dir()));
    let mut others: Vec<_> = others.map(|v| v.path().display().to_string()).collect();
    others.sort();
    others.insert(0, "/".into());
    others
}

fn keychain_error(e: security_framework::base::Error) -> io::Error {
    io::Error::other(e.to_string())
}

/// What the system's keychain keeps under this name, which is `new` if it keeps
/// nothing there, or what only an earlier program may read.
pub fn from_keychain(name: &str, new: &[u8]) -> io::Result<Vec<u8>> {
    use security_framework::os::macos::keychain::SecKeychain;

    // Nobody is there to be asked anything.
    let _quiet = SecKeychain::disable_user_interaction().map_err(keychain_error)?;
    let keychain = SecKeychain::open(KEYCHAIN).map_err(keychain_error)?;
    if let Ok((kept, _)) = keychain.find_generic_password(LABEL, name) {
        return Ok(kept.to_vec());
    }
    let _ = forget_in_keychain(name);
    keychain
        .add_generic_password(LABEL, name, new)
        .map_err(keychain_error)?;
    Ok(new.to_vec())
}

/// Fine if there is nothing.
pub fn forget_in_keychain(name: &str) -> Result<(), Error> {
    let arguments = ["delete-generic-password", "-s", LABEL, "-a", name, KEYCHAIN];
    tool("security", &arguments).map(drop)
}

/// All that is kept there of ours.
pub(crate) fn forget_all_in_keychain() {
    let arguments = ["delete-generic-password", "-s", LABEL, KEYCHAIN];
    // One at a time, until there is none.
    while tool("security", &arguments).is_ok() {}
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn it_starts_our_program_in_every_desktop() {
        let program = crate::Places::standard().program(&crate::REMOTE_AGENT);
        assert!(DEFINITION.contains(&format!("<string>{}</string>", program.display())));
        assert!(DEFINITION.contains(&format!("<string>{LABEL}</string>")));
    }

    #[test]
    fn we_are_at_the_other_end() {
        let (here, _there) = UnixStream::pair().unwrap();
        let peer = peer(&here).unwrap();
        assert_eq!(peer.process.cast_unsigned(), std::process::id());
        let me = std::env::current_exe().unwrap().canonicalize().unwrap();
        assert_eq!(peer.program.canonicalize().unwrap(), me);
        let account = account(peer.uid).unwrap();
        assert!(account.home.is_dir() && !account.name.is_empty());
        assert_eq!(super::account(4_000_000_000), None);
    }

    #[test]
    fn the_system_is_looked_at() {
        at_console().unwrap();
        assert_eq!(volumes()[0], "/");
        assert!(version() >= 12);
        // Only that it can be asked.
        waits_when_it_starts();
    }
}
