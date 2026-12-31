// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The logon sessions of a Linux device, as systemd's login manager knows
//! them, and starting a program in the desktop of one of them.
//!
//! A program finds a desktop by its environment. No service has that, so it is
//! read off a program that already runs there, together with the account and its
//! groups. That takes the rights of root outside of a unit's sandbox.

use std::{
    collections::HashMap,
    ffi::OsString,
    fs, io,
    os::unix::ffi::OsStringExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Mutex, PoisonError},
    time::SystemTime,
};

/// What draws in a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    X11,
    Wayland,
    /// A text console, or somebody connected through the network.
    Text,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Login {
    /// As the login manager has it.
    pub name: String,
    /// The same as a number.
    pub id: u32,
    pub user: String,
    pub uid: u32,
    pub kind: Kind,
    /// Nobody is signed in: it asks who there is.
    pub is_greeter: bool,
    /// It belongs to the device's own screens and keyboard.
    pub at_seat: bool,
    /// People in front of its screens see it now.
    pub active: bool,
    /// The locked screen of somebody who is signed in, where the desktop says.
    pub locked: bool,
    /// Where its programs are: the control group's last part.
    scope: String,
}

/// Greeters are called c1, c2 and so on; users' sessions are numbers.
fn number(name: &str) -> u32 {
    const GREETERS: u32 = 1 << 31;
    let digits = name.trim_start_matches('c');
    let number = digits.parse::<u32>().unwrap_or_else(|_| {
        name.bytes().fold(0x811c_9dc5, |hash, b| {
            (hash ^ u32::from(b)).wrapping_mul(0x0100_0193)
        })
    });
    if digits.len() == name.len() {
        number & !GREETERS
    } else {
        number | GREETERS
    }
}

const ASKED: [&str; 11] = [
    "Id",
    "Name",
    "User",
    "Type",
    "Class",
    "Active",
    "State",
    "Seat",
    "LockedHint",
    "Scope",
    "Remote",
];

/// What `loginctl show-session` says of several, with an empty line between
/// them.
fn read(text: &str) -> Vec<Login> {
    text.split("\n\n")
        .filter_map(|one| {
            let all: HashMap<&str, &str> = one.lines().filter_map(|l| l.split_once('=')).collect();
            let get = |name: &str| all.get(name).copied().unwrap_or_default();
            let class = get("Class");
            // The rest are no sessions of people: services, jobs by the clock.
            if !class.starts_with("user") && class != "greeter" || get("State") == "closing" {
                return None;
            }
            let name = Some(get("Id")).filter(|id| !id.is_empty())?;
            Some(Login {
                id: number(name),
                name: name.into(),
                user: get("Name").into(),
                uid: get("User").parse().ok()?,
                kind: match get("Type") {
                    "x11" => Kind::X11,
                    "wayland" => Kind::Wayland,
                    _ => Kind::Text,
                },
                is_greeter: class == "greeter",
                at_seat: get("Seat") == "seat0",
                active: get("Active") == "yes",
                locked: get("LockedHint") == "yes",
                scope: get("Scope").into(),
            })
        })
        .collect()
}

fn loginctl(arguments: &[&str]) -> io::Result<String> {
    let done = Command::new("loginctl")
        .args(arguments)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()?;
    if done.status.success() {
        Ok(String::from_utf8_lossy(&done.stdout).into_owned())
    } else {
        Err(io::Error::other("the login manager does not answer"))
    }
}

/// When a session last came, went or changed.
type Stamp = [Option<SystemTime>; 2];

fn stamp() -> Stamp {
    ["/run/systemd/sessions", "/run/systemd/seats"]
        .map(|p| fs::metadata(p).and_then(|m| m.modified()).ok())
}

/// All sessions of people there are. Asks the login manager only when
/// something changed: this is looked at all the time.
pub fn all() -> io::Result<Vec<Login>> {
    static KNOWN: Mutex<Option<(Stamp, Vec<Login>)>> = Mutex::new(None);
    let now = stamp();
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((then, logins)) = &*known
        && *then == now
        && now[0].is_some()
    {
        return Ok(logins.clone());
    }
    let list = loginctl(&["list-sessions", "--no-legend", "--no-pager"])?;
    let names: Vec<&str> = list
        .lines()
        .filter_map(|l| l.split_whitespace().next())
        .collect();
    let logins = if names.is_empty() {
        Vec::new()
    } else {
        let mut arguments = vec!["show-session", "--no-pager"];
        for property in &ASKED {
            arguments.extend(["-p", property]);
        }
        arguments.extend(names);
        read(&loginctl(&arguments)?)
    };
    *known = Some((now, logins.clone()));
    Ok(logins)
}

/// Whether the screen of this session is locked now, where its desktop says so.
pub fn is_locked(name: &str) -> bool {
    // It could be taken for an option otherwise.
    let is_name = !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric());
    let asked = ["show-session", "--no-pager", "-p", "LockedHint", name];
    is_name && loginctl(&asked).is_ok_and(|said| said.trim() == "LockedHint=yes")
}

/// Whether this device has anything that would show a desktop.
pub fn has_desktop() -> bool {
    // What the system starts at boot, where that is a desktop.
    let manager = Path::new("/etc/systemd/system/display-manager.service");
    manager.exists() || all().is_ok_and(|all| all.iter().any(|l| l.kind != Kind::Text))
}

/// What a program needs to know to be part of a desktop. Nothing else of that
/// account's environment is taken over.
const TAKEN: [&str; 24] = [
    "DBUS_SESSION_BUS_ADDRESS",
    "DESKTOP_SESSION",
    "DISPLAY",
    "HOME",
    "KDE_FULL_SESSION",
    "KDE_SESSION_VERSION",
    "LANG",
    "LC_ALL",
    "LOGNAME",
    "PATH",
    "PULSE_SERVER",
    "SHELL",
    "USER",
    "WAYLAND_DISPLAY",
    "XAUTHORITY",
    "XDG_CACHE_HOME",
    "XDG_CONFIG_HOME",
    "XDG_CURRENT_DESKTOP",
    "XDG_DATA_DIRS",
    "XDG_DATA_HOME",
    "XDG_RUNTIME_DIR",
    "XDG_SESSION_CLASS",
    "XDG_SESSION_ID",
    "XDG_SESSION_TYPE",
];

/// The desktop of a session, for programs that are to run there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Desktop {
    pub environment: Vec<(String, OsString)>,
    uid: u32,
    gid: u32,
    /// The groups of whoever is signed in, as numbers.
    groups: Vec<u32>,
}

/// One process, as far as it can be seen.
struct Process {
    desktop: Desktop,
    /// The higher, the more surely it is of the desktop.
    fits: u32,
}

fn look_at(process: &Path, login: &Login) -> Option<Process> {
    let status = fs::read_to_string(process.join("status")).ok()?;
    let numbers = |name: &str| -> Option<Vec<u32>> {
        let line = status.lines().find_map(|l| l.strip_prefix(name))?;
        Some(line.split_whitespace().flat_map(str::parse).collect())
    };
    let uid = *numbers("Uid:")?.first()?;
    if uid != login.uid {
        return None;
    }
    let group = fs::read_to_string(process.join("cgroup")).ok()?;
    let is_within = |unit: &str| group.trim_end().split('/').any(|part| part == unit);
    let in_scope = !login.scope.is_empty() && is_within(&login.scope);
    // Newer desktops run most of theirs beside the session.
    if !in_scope && !is_within(&format!("user@{uid}.service")) {
        return None;
    }
    let all = fs::read(process.join("environ")).ok()?;
    let mut environment: Vec<(String, OsString)> = Vec::new();
    for one in all.split(|b| *b == 0) {
        let Some(at) = one.iter().position(|b| *b == b'=') else {
            continue;
        };
        let name = String::from_utf8_lossy(&one[..at]);
        if TAKEN.contains(&name.as_ref()) {
            environment.push((
                name.into_owned(),
                OsString::from_vec(one[at + 1..].to_vec()),
            ));
        }
    }
    let get = |name: &str| {
        let found = environment.iter().find(|(n, v)| n == name && !v.is_empty());
        found.map(|(_, v)| v.to_string_lossy())
    };
    // A display of another computer has that one's name before the colon.
    let has_display = get("DISPLAY").is_some_and(|d| d.starts_with(':'));
    let has_wayland = get("WAYLAND_DISPLAY").is_some();
    let draws = match login.kind {
        Kind::X11 => has_display && !has_wayland,
        Kind::Wayland => has_wayland,
        Kind::Text => false,
    };
    // Another session of the same account.
    let other = get("XDG_SESSION_ID").is_some_and(|id| id != login.name);
    if !draws || other && !in_scope {
        return None;
    }
    let fits = [
        in_scope,
        get("XAUTHORITY").is_some(),
        get("DBUS_SESSION_BUS_ADDRESS").is_some(),
        get("XDG_CURRENT_DESKTOP").is_some(),
    ];
    Some(Process {
        desktop: Desktop {
            environment,
            uid,
            gid: *numbers("Gid:")?.first()?,
            groups: numbers("Groups:").unwrap_or_default(),
        },
        fits: fits.iter().fold(0, |sum, f| sum << 1 | u32::from(*f)),
    })
}

fn find(processes: &Path, login: &Login) -> io::Result<Desktop> {
    let mut best: Option<Process> = None;
    for entry in fs::read_dir(processes)?.flatten() {
        let is_one = entry.file_name().to_string_lossy().parse::<u32>().is_ok();
        let Some(found) = is_one.then(|| look_at(&entry.path(), login)).flatten() else {
            continue;
        };
        if best.as_ref().is_none_or(|b| b.fits < found.fits) {
            best = Some(found);
        }
    }
    best.map(|b| b.desktop)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "nothing runs in this desktop yet"))
}

impl Login {
    /// Its desktop, once something runs there.
    pub fn desktop(&self) -> io::Result<Desktop> {
        find(Path::new("/proc"), self)
    }
}

impl Desktop {
    pub fn get(&self, name: &str) -> Option<&OsString> {
        let found = self.environment.iter().find(|(n, _)| n == name);
        found.map(|(_, v)| v).filter(|v| !v.is_empty())
    }

    /// The folder whose files lie on it.
    pub fn folder(&self) -> Option<PathBuf> {
        folder_by(|name| self.get(name).cloned())
    }

    /// A program that is to run there, as whoever is signed in.
    pub fn command(&self, program: &Path) -> Command {
        let mut command = if rustix::process::getuid().as_raw() == self.uid {
            Command::new(program)
        } else {
            let mut command = Command::new("setpriv");
            let groups: Vec<String> = self.groups.iter().map(u32::to_string).collect();
            command
                .arg(format!("--reuid={}", self.uid))
                .arg(format!("--regid={}", self.gid));
            if groups.is_empty() {
                command.arg("--clear-groups");
            } else {
                command.arg(format!("--groups={}", groups.join(",")));
            }
            command.args(["--inh-caps=-all", "--"]).arg(program);
            command
        };
        command
            .env_clear()
            .envs(self.environment.iter().map(|(n, v)| (n, v)))
            .current_dir("/");
        if self.get("PATH").is_none() {
            command.env("PATH", "/usr/local/bin:/usr/bin:/bin");
        }
        command
    }
}

/// The folder whose files lie on the desktop this program is in.
pub fn desktop_folder() -> Option<PathBuf> {
    folder_by(|name| std::env::var_os(name))
}

fn folder_by(get: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let home = PathBuf::from(get("HOME")?);
    let config = get("XDG_CONFIG_HOME").map(PathBuf::from);
    let config = config.unwrap_or_else(|| home.join(".config"));
    let named = fs::read_to_string(config.join("user-dirs.dirs")).ok();
    let named = named.and_then(|text| desktop_in(&text, &home));
    let folders = [named, Some(home.join("Desktop")), Some(home.clone())];
    folders.into_iter().flatten().find(|f| f.is_dir())
}

/// `XDG_DESKTOP_DIR="$HOME/Desktop"`, as `xdg-user-dirs` writes it.
fn desktop_in(text: &str, home: &Path) -> Option<PathBuf> {
    let line = text
        .lines()
        .find_map(|l| l.trim().strip_prefix("XDG_DESKTOP_DIR="))?;
    let value = line.trim().trim_matches('"');
    match value.strip_prefix("$HOME") {
        Some(rest) => Some(home.join(rest.trim_start_matches('/'))),
        None => Some(PathBuf::from(value)).filter(|p| p.is_absolute()),
    }
}

/// The folders where files are, for whoever looks for one: the whole system,
/// and what is attached to it.
pub fn drives() -> Vec<String> {
    drives_in(&fs::read_to_string("/proc/self/mounts").unwrap_or_default())
}

fn drives_in(mounts: &str) -> Vec<String> {
    let mut drives = vec!["/".to_owned()];
    for line in mounts.lines() {
        let mut parts = line.split(' ');
        let (Some(what), Some(place)) = (parts.next(), parts.next()) else {
            continue;
        };
        // What people attach or an administrator has mounted, not the parts of
        // the system itself.
        let attached = ["/media/", "/run/media/", "/mnt", "/srv"];
        let is_network = what.starts_with("//") || what.contains(":/");
        if attached.iter().any(|a| place.starts_with(a)) || is_network {
            // Spaces are written as numbers there.
            let place = place.replace("\\040", " ").replace("\\011", "\t");
            if !drives.contains(&place) {
                drives.push(place);
            }
        }
    }
    drives
}

/// Restarts in a moment, whatever is open: there is time to say so.
pub fn restart() -> io::Result<()> {
    let done = Command::new("systemd-run")
        .args(["--quiet", "--collect", "--on-active=3"])
        .args(["--timer-property=AccuracySec=100ms"])
        .args(["systemctl", "reboot", "--ignore-inhibitors"])
        .stdin(Stdio::null())
        .output()?;
    if done.status.success() {
        return Ok(());
    }
    let why = String::from_utf8_lossy(&done.stderr);
    let why = why.split_whitespace().collect::<Vec<_>>().join(" ");
    Err(io::Error::other(why))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    const SAID: &str = "Id=2\nUser=1000\nName=anna\nSeat=seat0\nRemote=no\nScope=session-2.scope\n\
        Type=x11\nClass=user\nActive=yes\nState=active\nLockedHint=no\n\n\
        Id=c1\nUser=117\nName=gdm\nSeat=seat0\nRemote=no\nScope=session-c1.scope\nType=wayland\n\
        Class=greeter\nActive=no\nState=online\nLockedHint=no\n\n\
        Id=5\nUser=1001\nName=ben\nSeat=\nRemote=yes\nScope=session-5.scope\nType=tty\nClass=user\n\
        Active=yes\nState=active\nLockedHint=no\n\n\
        Id=3\nUser=1000\nName=anna\nSeat=\nScope=user@1000.service\nType=unspecified\n\
        Class=manager\nActive=yes\nState=active\nLockedHint=no\n\n\
        Id=9\nUser=1000\nName=anna\nSeat=seat0\nScope=session-9.scope\nType=x11\nClass=user\n\
        Active=no\nState=closing\nLockedHint=no\n";

    #[test]
    fn sessions_of_people_are_read() {
        let all = read(SAID);
        let names: Vec<_> = all.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["2", "c1", "5"]);
        assert_eq!((all[0].id, all[0].uid, all[0].kind), (2, 1000, Kind::X11));
        assert!(all[0].at_seat && all[0].active && !all[0].is_greeter);
        assert!(all[1].is_greeter && !all[1].active);
        assert_eq!(all[1].id, 1 << 31 | 1);
        assert_eq!(all[2].kind, Kind::Text);
        assert!(!all[2].at_seat);
        assert!(read("").is_empty());
    }

    struct Pretend<'a> {
        id: u32,
        uid: u32,
        unit: &'a str,
        environment: &'a [&'a str],
    }

    fn proc_with(all: &[Pretend<'_>]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for p in all {
            let at = dir.path().join(p.id.to_string());
            fs::create_dir(&at).unwrap();
            let uid = p.uid;
            let status = format!(
                "Name:\tx\nUid:\t{uid}\t{uid}\t{uid}\t{uid}\nGid:\t100\t100\t100\t100\n\
                 Groups:\t44 100 \n"
            );
            fs::write(at.join("status"), status).unwrap();
            let group = format!("0::/user.slice/user-{uid}.slice/{}/x\n", p.unit);
            fs::write(at.join("cgroup"), group).unwrap();
            fs::write(at.join("environ"), p.environment.join("\0")).unwrap();
        }
        fs::create_dir(dir.path().join("self")).unwrap();
        dir
    }

    #[test]
    fn a_desktop_is_known_by_what_runs_there() {
        let login = &read(SAID)[0];
        let one = |id, uid, unit, environment| Pretend {
            id,
            uid,
            unit,
            environment,
        };
        let nothing = proc_with(&[
            // Somebody else, a display on another computer, and no display.
            one(1, 1001, "session-2.scope", &["DISPLAY=:0"]),
            one(2, 1000, "session-2.scope", &["DISPLAY=localhost:10.0"]),
            one(3, 1000, "session-2.scope", &["HOME=/home/anna"]),
            one(4, 1000, "session-7.scope", &["DISPLAY=:7"]),
            one(
                5,
                1000,
                "user@1000.service",
                &["DISPLAY=:7", "XDG_SESSION_ID=7"],
            ),
        ]);
        let e = find(nothing.path(), login).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound);

        let some = proc_with(&[
            one(
                1,
                1000,
                "user@1000.service",
                &["DISPLAY=:0", "XAUTHORITY=/b"],
            ),
            one(
                2,
                1000,
                "session-2.scope",
                &[
                    "DISPLAY=:0",
                    "XAUTHORITY=/a",
                    "LD_PRELOAD=/evil.so",
                    "HOME=/home/a b",
                ],
            ),
            one(3, 1000, "session-2.scope", &["DISPLAY=:0"]),
        ]);
        let found = find(some.path(), login).unwrap();
        assert_eq!(found.get("XAUTHORITY").unwrap(), "/a");
        assert_eq!(found.get("HOME").unwrap(), "/home/a b");
        assert_eq!(found.get("LD_PRELOAD"), None);
        let command = found.command(Path::new("/opt/x"));
        assert_eq!(command.get_program(), "setpriv");
        let arguments: Vec<_> = command.get_args().collect();
        let wanted = [
            "--reuid=1000",
            "--regid=100",
            "--groups=44,100",
            "--inh-caps=-all",
            "--",
            "/opt/x",
        ];
        assert_eq!(arguments, wanted);
    }

    #[test]
    fn the_desktop_s_folder_may_have_another_name() {
        let home = Path::new("/home/anna");
        let named = "# written by xdg\nXDG_DESKTOP_DIR=\"$HOME/Schreibtisch\"\nXDG_X=\"y\"";
        assert_eq!(desktop_in(named, home).unwrap(), home.join("Schreibtisch"));
        let far = "XDG_DESKTOP_DIR=\"/data/desk\"";
        assert_eq!(desktop_in(far, home).unwrap(), Path::new("/data/desk"));
        assert_eq!(desktop_in("XDG_DESKTOP_DIR=\"desk\"", home), None);
        assert_eq!(desktop_in("", home), None);
    }

    #[test]
    fn what_is_attached_is_a_drive() {
        let mounts = "/dev/sda1 / ext4 rw 0 0\nproc /proc proc rw 0 0\n\
            /dev/sdb1 /media/anna/MY\\040STICK vfat rw 0 0\n/dev/sda2 /boot ext4 rw 0 0\n\
            nas:/home /data nfs rw 0 0\n/dev/loop1 /snap/x squashfs ro 0 0\n";
        assert_eq!(drives_in(mounts), ["/", "/media/anna/MY STICK", "/data"]);
    }
}
