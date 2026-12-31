// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The real desktops of a device.

use std::{io, path::PathBuf, sync::Arc};

use crate::{Desktops, Tray};

/// The desktops of this system, for `program` to run in.
pub fn system(program: PathBuf) -> Arc<dyn Desktops> {
    Arc::new(platform::System(program))
}

/// A child process that ends with this.
#[cfg(unix)]
struct Child {
    child: std::process::Child,
    /// The unit it is in, if it has one.
    unit: Option<&'static str>,
}

#[cfg(unix)]
impl Child {
    fn start(mut command: std::process::Command, unit: Option<&'static str>) -> io::Result<Tray> {
        use std::process::Stdio;

        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let (to, from) = (child.stdin.take(), child.stdout.take());
        let guard = Self { child, unit };
        let missing = || io::Error::other("no pipe to the tray");
        Ok(Tray {
            to: Box::new(to.ok_or_else(missing)?),
            from: Box::new(from.ok_or_else(missing)?),
            guard: Box::new(guard),
        })
    }
}

#[cfg(unix)]
impl Drop for Child {
    fn drop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            #[cfg(target_os = "linux")]
            if let Some(unit) = self.unit {
                service::contained::end_unit(unit);
            }
            let _ = self.child.kill();
        }
        // Somebody has to take note of its end.
        let _ = self.child.wait();
        let _ = self.unit;
    }
}

#[cfg(windows)]
mod platform {
    use service::contained::{Program, start_as_person};

    use super::{Desktops, PathBuf, Tray, io};

    pub struct System(pub PathBuf);

    impl Desktops for System {
        fn signed_in(&self) -> Vec<u32> {
            let all = service::os::sessions().unwrap_or_default().into_iter();
            all.filter(|s| s.user.is_some()).map(|s| s.id).collect()
        }

        fn start(&self, desktop: u32) -> io::Result<Tray> {
            let (theirs, to) = io::pipe()?;
            let (from, output) = io::pipe()?;
            let program = Program {
                program: self.0.clone(),
                directory: self.0.parent().map(Into::into).unwrap_or_default(),
                ..Program::default()
            };
            let started = start_as_person(&program, desktop, theirs, output)?;
            Ok(Tray {
                to: Box::new(to),
                from: Box::new(from),
                guard: Box::new(started),
            })
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::process::Command;

    use service::desktops;

    use super::{Child, Desktops, PathBuf, Tray, io};

    pub struct System(pub PathBuf);

    impl Desktops for System {
        fn signed_in(&self) -> Vec<u32> {
            desktops::people()
        }

        fn start(&self, desktop: u32) -> io::Result<Tray> {
            // Into the person's part of launchd first, and then to their
            // rights: the menu bar is only found from there.
            let person = desktops::account(desktop)
                .ok_or_else(|| io::Error::other("no account has this number"))?;
            let mut command = Command::new("/bin/launchctl");
            command
                .args(["asuser", &desktop.to_string(), "/usr/bin/sudo", "-n", "-u"])
                .args([&person.name, "--", "/usr/bin/env"])
                .arg(format!("HOME={}", person.home.display()))
                .arg(&self.0)
                .current_dir("/");
            Child::start(command, None)
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::process::Command;

    use service::contained::{end_unit, has_units};

    use super::{Child, Desktops, PathBuf, Tray, io};

    const UNIT: &str = "outpost-tray.service";

    /// One program for all desktops: the agent's sandbox keeps it from looking
    /// for them and from starting anything as somebody else, so that systemd
    /// starts one that may.
    pub struct System(pub PathBuf);

    impl Desktops for System {
        fn signed_in(&self) -> Vec<u32> {
            vec![0]
        }

        fn start(&self, _: u32) -> io::Result<Tray> {
            if !has_units() {
                let mut command = Command::new(&self.0);
                command.arg("all");
                return Child::start(command, None);
            }
            // One that hangs would keep the name.
            end_unit(UNIT);
            let mut command = Command::new("systemd-run");
            command
                .args(["--quiet", "--collect", "--wait", "--pipe"])
                .arg(format!("--unit={UNIT}"))
                .arg("--description=Outpost's icon in the trays of this device")
                .arg("--property=BindsTo=outpost-agent.service")
                .args([
                    "--property=ProtectSystem=strict",
                    "--property=ProtectClock=yes",
                ])
                .args([
                    "--property=ProtectKernelModules=yes",
                    "--property=ProtectKernelLogs=yes",
                ])
                .arg("--")
                .arg(&self.0)
                .arg("all");
            Child::start(command, Some(UNIT))
        }
    }
}

/// What the one for all desktops does on Linux: it has one in each, passes on
/// what it is told, and ends with its input.
#[cfg(target_os = "linux")]
pub fn relay() -> io::Result<()> {
    use std::thread;

    use tokio::sync::watch;
    use wire::{TrayNews, TrayState, pipe};

    let state = watch::Sender::new(TrayState::default());
    let problem = watch::Sender::new(String::new());
    let all = keep_all(state.subscribe(), problem.clone());
    let mut news = problem.subscribe();
    thread::spawn(move || {
        while let Ok(now) = pipe::read::<TrayState>(&mut io::stdin()) {
            state.send_replace(now);
        }
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let telling = async {
            loop {
                let problem = news.borrow_and_update().clone();
                let said = TrayNews {
                    is_shown: problem.is_empty(),
                    problem,
                };
                if pipe::write(&mut io::stdout(), &said).is_err() || news.changed().await.is_err() {
                    return;
                }
            }
        };
        tokio::select! {
            () = all => {}
            () = telling => {}
        }
    });
    runtime.shutdown_background();
    Ok(())
}

#[cfg(target_os = "linux")]
fn keep_all(
    state: tokio::sync::watch::Receiver<wire::TrayState>,
    problem: tokio::sync::watch::Sender<String>,
) -> impl Future<Output = ()> {
    crate::keep(Arc::new(People), state, problem)
}

/// Everybody who is signed in to a desktop.
#[cfg(target_os = "linux")]
struct People;

#[cfg(target_os = "linux")]
impl Desktops for People {
    fn signed_in(&self) -> Vec<u32> {
        use service::logins::{Kind, all};

        let all = all().unwrap_or_default().into_iter();
        all.filter(|l| !l.is_greeter && l.kind != Kind::Text)
            .map(|l| l.id)
            .collect()
    }

    fn start(&self, desktop: u32) -> io::Result<Tray> {
        let all = service::logins::all()?;
        let login = all.iter().find(|l| l.id == desktop);
        let login = login.ok_or_else(|| io::Error::other("this desktop is gone"))?;
        let program = std::env::current_exe()?;
        Child::start(login.desktop()?.command(&program), None)
    }
}
