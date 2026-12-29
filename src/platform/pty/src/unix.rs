// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

use std::{
    ffi::OsStr,
    fs::{self, File},
    io,
    os::{
        fd::{AsFd, OwnedFd},
        unix::ffi::OsStrExt,
    },
    path::{Path, PathBuf},
    time::Duration,
};

use rustix::{
    fs::{Mode, OFlags},
    io::{FdFlags, fcntl_setfd},
    process::{Pid, Signal, getuid, ioctl_tiocsctty, kill_process, setsid},
    pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt},
    termios::{Winsize, tcgetwinsize, tcsetwinsize},
};
use tokio::{process::Command, sync::watch};

use crate::{Shell, Size};

/// What the names of terminals' units begin with.
#[cfg(target_os = "linux")]
pub const UNIT: &str = "outpost-terminal-";

/// What has to end with the terminal.
enum Group {
    /// The shell leads a session, in which it gives every command a process
    /// group of its own.
    Session(Pid),
    #[cfg(target_os = "linux")]
    Unit(String),
}

pub struct Terminal {
    master: OwnedFd,
    /// Kept open, or the output would end before the shell has opened it.
    slave: Option<OwnedFd>,
    ended: watch::Receiver<bool>,
    group: Option<Group>,
    /// The size it was given last.
    size: watch::Sender<Size>,
}

/// A shell has long set the size by then, if it does.
const SET_AGAIN_AFTER: [Duration; 2] = [Duration::from_millis(50), Duration::from_millis(250)];

fn size_of(size: Size) -> Winsize {
    Winsize {
        ws_row: size.rows,
        ws_col: size.columns,
        ws_xpixel: 0,
        ws_ypixel: 0,
    }
}

/// The account's shell and home directory.
fn account() -> (PathBuf, PathBuf) {
    let id = getuid().as_raw().to_string();
    let accounts = fs::read_to_string("/etc/passwd").unwrap_or_default();
    let fields = accounts
        .lines()
        .map(|l| l.split(':').collect::<Vec<_>>())
        .find(|f| f.len() == 7 && f[2] == id);
    let (home, shell) = fields.map_or(("", ""), |f| (f[5], f[6]));
    let shell = Path::new(shell);
    let home = Path::new(home);
    (
        // Some accounts have one that only says goodbye.
        if shell.is_file() && !shell.ends_with("nologin") && !shell.ends_with("false") {
            shell.to_owned()
        } else {
            "/bin/sh".into()
        },
        if home.is_dir() { home } else { Path::new("/") }.to_owned(),
    )
}

fn environment(shell: &Path, home: &Path) -> Vec<(&'static str, String)> {
    let user = if getuid().is_root() {
        "root".to_owned()
    } else {
        std::env::var("USER").unwrap_or_default()
    };
    let mut environment = vec![
        ("TERM", "xterm-256color".to_owned()),
        ("COLORTERM", "truecolor".to_owned()),
        ("SHELL", shell.display().to_string()),
        ("HOME", home.display().to_string()),
        ("USER", user.clone()),
        ("LOGNAME", user),
    ];
    if std::env::var_os("LANG").is_none() {
        let language = if cfg!(target_os = "macos") {
            "en_US.UTF-8"
        } else {
            "C.UTF-8"
        };
        environment.push(("LANG", language.to_owned()));
    }
    environment
}

impl Terminal {
    pub fn open(_: Shell, size: Size, name: &str) -> io::Result<(Self, File, File)> {
        let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY)?;
        fcntl_setfd(&master, FdFlags::CLOEXEC)?;
        grantpt(&master)?;
        unlockpt(&master)?;
        let path = ptsname(&master, Vec::new())?;
        let flags = OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC;
        let slave = rustix::fs::open(&path, flags, Mode::empty())?;
        tcsetwinsize(&master, size_of(size))?;

        let (shell, home) = account();
        let environment = environment(&shell, &home);
        let path = PathBuf::from(OsStr::from_bytes(path.to_bytes()));
        let (mut command, unit) = command(&shell, &home, &environment, &path, &slave, name)?;
        let mut child = command.spawn()?;
        // It has the terminal open as well.
        drop(command);
        let group = match unit {
            Some(unit) => unit,
            None => child
                .id()
                .and_then(|id| Pid::from_raw(id.cast_signed()))
                .map(Group::Session)
                .ok_or_else(|| io::Error::other("it has no process id"))?,
        };
        let (tell, ended) = watch::channel(false);
        tokio::spawn(async move {
            let _ = child.wait().await;
            tell.send_replace(true);
        });
        let (reader, writer) = (master.try_clone()?.into(), master.try_clone()?.into());
        let terminal = Self {
            master,
            slave: Some(slave),
            ended,
            group: Some(group),
            size: watch::Sender::new(size),
        };
        Ok((terminal, reader, writer))
    }

    /// A shell that is about to ask for a line reads the size and sets it
    /// again. If this comes in between, it is undone: so it is looked at once
    /// more.
    pub fn resize(&self, size: Size) -> io::Result<()> {
        tcsetwinsize(&self.master, size_of(size))?;
        self.size.send_replace(size);
        let (master, wanted) = (self.master.try_clone()?, self.size.subscribe());
        tokio::spawn(async move {
            for after in SET_AGAIN_AFTER {
                tokio::time::sleep(after).await;
                // Another one looks after itself.
                if wanted.has_changed().unwrap_or(true) {
                    return;
                }
                let is = tcgetwinsize(&master);
                if is.is_ok_and(|is| (is.ws_row, is.ws_col) != (size.rows, size.columns)) {
                    let _ = tcsetwinsize(&master, size_of(size));
                }
            }
        });
        Ok(())
    }

    pub async fn wait(&mut self) {
        let _ = self.ended.wait_for(|e| *e).await;
    }

    pub async fn end(&mut self) {
        while self.group.as_ref().is_some_and(Group::kill) || !*self.ended.borrow() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        self.group = None;
        self.slave = None;
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        if let Some(group) = &self.group {
            group.kill();
        }
    }
}

/// The command that starts the shell in this terminal, and what then has to
/// end if that is not its session.
fn command(
    shell: &Path,
    home: &Path,
    environment: &[(&'static str, String)],
    #[cfg_attr(not(target_os = "linux"), expect(unused_variables))] terminal: &Path,
    slave: &OwnedFd,
    #[cfg_attr(not(target_os = "linux"), expect(unused_variables))] name: &str,
) -> io::Result<(Command, Option<Group>)> {
    #[cfg(target_os = "linux")]
    if service::contained::has_units() {
        let unit = format!("{UNIT}{name}.service");
        let mut command = Command::new("systemd-run");
        command
            .args(["--quiet", "--collect", "--wait"])
            .arg(format!("--unit={unit}"))
            .arg("--description=Outpost terminal")
            .args(
                ["StandardInput", "StandardOutput", "StandardError"]
                    .map(|s| format!("--property={s}=tty")),
            )
            .arg(format!("--property=TTYPath={}", terminal.display()))
            // Whatever is left ends with the shell.
            .arg("--property=KillMode=control-group")
            .arg("--property=SendSIGHUP=yes")
            .arg("--property=TimeoutStopSec=1s")
            .arg(format!("--property=WorkingDirectory={}", home.display()))
            .args(environment.iter().map(|(n, v)| format!("--setenv={n}={v}")))
            .arg("--")
            .arg(shell)
            .arg("-l")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        return Ok((command, Some(Group::Unit(unit))));
    }
    let mut command = Command::new(shell);
    let mut login = std::ffi::OsString::from("-");
    login.push(shell.file_name().unwrap_or(shell.as_os_str()));
    command
        .arg0(login)
        .envs(environment.iter().map(|(n, v)| (n, v)))
        .current_dir(home)
        .stdin(slave.try_clone()?)
        .stdout(slave.try_clone()?)
        .stderr(slave.try_clone()?);
    lead_session(&mut command);
    Ok((command, None))
}

/// Makes the process the leader of a session whose terminal is its input.
#[allow(unsafe_code)]
fn lead_session(command: &mut Command) {
    let begin = || {
        setsid()?;
        ioctl_tiocsctty(rustix::stdio::stdin().as_fd())?;
        Ok(())
    };
    // SAFETY: between fork and exec this makes two system calls and nothing
    // else: it neither allocates nor takes a lock.
    unsafe { command.pre_exec(begin) };
}

/// A process: its id, its parent's and its session's, which is 0 for the
/// kernel's own, and whether it is only a name left for its parent to read.
struct Process {
    id: Pid,
    parent: i32,
    session: i32,
    is_gone: bool,
}

#[cfg(target_os = "linux")]
fn processes() -> Vec<Process> {
    let Ok(all) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    all.flatten()
        .filter_map(|entry| {
            let id = entry.file_name().to_str()?.parse().ok()?;
            let stat = fs::read_to_string(entry.path().join("stat")).ok()?;
            // Its name comes in parentheses, and may have some itself.
            let mut fields = stat.rsplit_once(')')?.1.split_ascii_whitespace();
            Some(Process {
                id: Pid::from_raw(id)?,
                is_gone: fields.next()? == "Z",
                parent: fields.next()?.parse().ok()?,
                // Between them is its process group.
                session: fields.nth(1)?.parse().ok()?,
            })
        })
        .collect()
}

#[cfg(not(target_os = "linux"))]
fn processes() -> Vec<Process> {
    let Ok(listed) = std::process::Command::new("/bin/ps")
        .args(["-A", "-o", "pid=,ppid=,stat="])
        .output()
    else {
        return Vec::new();
    };
    String::from_utf8_lossy(&listed.stdout)
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_ascii_whitespace();
            let id = Pid::from_raw(fields.next()?.parse().ok()?)?;
            Some(Process {
                id,
                session: rustix::process::getsid(Some(id))
                    .map_or(0, |session| session.as_raw_nonzero().get()),
                parent: fields.next()?.parse().ok()?,
                is_gone: fields.next()?.starts_with('Z'),
            })
        })
        .collect()
}

/// Everything in the leader's session, and whatever that started and has not
/// let go of.
fn everything(leader: Pid) -> Vec<Pid> {
    let processes = processes();
    let mut found: Vec<Pid> = processes
        .iter()
        .filter(|p| p.id == leader || p.session == leader.as_raw_nonzero().get())
        .map(|p| p.id)
        .collect();
    let mut at = 0;
    while let Some(parent) = found.get(at).map(|p| p.as_raw_nonzero().get()) {
        for p in processes.iter().filter(|p| p.parent == parent) {
            if !found.contains(&p.id) {
                found.push(p.id);
            }
        }
        at += 1;
    }
    found.retain(|f| processes.iter().any(|p| p.id == *f && !p.is_gone));
    found
}

impl Group {
    /// Kills it; whether there was anything left to kill.
    fn kill(&self) -> bool {
        match self {
            Self::Session(leader) => {
                let left = everything(*leader);
                for process in &left {
                    let _ = kill_process(*process, Signal::KILL);
                }
                !left.is_empty()
            }
            // Its shell's end is what tells.
            #[cfg(target_os = "linux")]
            Self::Unit(unit) => {
                service::contained::end_unit(unit);
                false
            }
        }
    }
}
