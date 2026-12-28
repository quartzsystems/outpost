// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

use std::{
    io::{self, PipeWriter},
    os::unix::process::ExitStatusExt,
    process::{ExitStatus, Stdio},
    time::Duration,
};

use rustix::process::{Pid, Signal, kill_process_group};
use tokio::process::{Child, Command};

use super::Program;

/// How everything is found that has to end.
enum Group {
    Processes(Pid),
    #[cfg(target_os = "linux")]
    Unit(String),
}

pub struct Running {
    child: Child,
    group: Option<Group>,
    /// Ends the group if this process is gone before it.
    guard: Option<Child>,
}

fn code(status: ExitStatus) -> i32 {
    // As shells have it.
    status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
}

pub fn start(program: &Program, output: PipeWriter) -> io::Result<Running> {
    #[cfg(target_os = "linux")]
    if has_units() && !program.unit.is_empty() {
        return units::start(program, output);
    }
    let mut command = Command::new(&program.program);
    command
        .args(&program.arguments)
        .envs(program.environment.iter().map(|(n, v)| (n, v)))
        .current_dir(&program.directory)
        .stdin(Stdio::null())
        .stderr(output.try_clone()?)
        .stdout(output)
        .process_group(0);
    let child = command.spawn()?;
    // It holds the pipe's other end, which must close when the program ends.
    drop(command);
    let pid = child
        .id()
        .and_then(|id| Pid::from_raw(id.cast_signed()))
        .ok_or_else(|| io::Error::other("it has no process id"))?;
    let mut running = Running {
        child,
        group: Some(Group::Processes(pid)),
        guard: None,
    };
    running.guard = Some(guard(pid)?);
    Ok(running)
}

/// Twice, since what is only just being started can be missed.
const GUARD: &str = r#"read _; kill -KILL -- "-$1"; sleep 0.1; kill -KILL -- "-$1""#;

/// A process that waits for this one to end, however that happens: the
/// system then closes its input.
fn guard(group: Pid) -> io::Result<Child> {
    Command::new("/bin/sh")
        .args(["-c", GUARD, "sh"])
        .arg(group.as_raw_nonzero().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
}

impl Running {
    pub async fn wait(&mut self) -> io::Result<i32> {
        self.child.wait().await.map(code)
    }

    pub fn release(&mut self) {
        self.group = None;
        self.dismiss();
    }

    /// The guard must be gone before its input is closed.
    fn dismiss(&mut self) {
        if let Some(guard) = &mut self.guard {
            let _ = guard.start_kill();
        }
    }

    fn kill(&self) {
        match &self.group {
            Some(Group::Processes(group)) => {
                let _ = kill_process_group(*group, Signal::KILL);
            }
            #[cfg(target_os = "linux")]
            Some(Group::Unit(unit)) => end_unit(unit),
            None => {}
        }
    }

    pub async fn end(&mut self) {
        // A unit may only just be starting: until it has ended, again.
        while self.group.is_some() {
            self.kill();
            let gone = tokio::time::timeout(Duration::from_millis(500), self.child.wait());
            if gone.await.is_ok() {
                break;
            }
        }
        if let Some(Group::Processes(group)) = &self.group {
            // Something that was only just being started can be missed. For a
            // moment what is left may also be there in name only.
            for _ in 0..200 {
                match kill_process_group(*group, Signal::KILL) {
                    Err(rustix::io::Errno::SRCH) => break,
                    _ => tokio::time::sleep(Duration::from_millis(10)).await,
                }
            }
        }
        self.release();
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        // The guard does it again, now that nobody holds its input.
        self.kill();
    }
}

/// Whether programs get units of their own: only root may start any.
#[cfg(target_os = "linux")]
pub fn has_units() -> bool {
    use std::sync::OnceLock;

    static UNITS: OnceLock<bool> = OnceLock::new();
    *UNITS.get_or_init(|| {
        rustix::process::geteuid().is_root() && std::path::Path::new("/run/systemd/system").exists()
    })
}

/// Kills everything in the units this names, which may be a pattern.
#[cfg(target_os = "linux")]
pub fn end_unit(unit: &str) {
    // An error means that there is none.
    let _ = std::process::Command::new("systemctl")
        .args(["kill", "--signal=KILL", "--", unit])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(target_os = "linux")]
mod units {
    use std::path::Path;

    use super::{Command, Group, PipeWriter, Program, Running, Stdio, io};

    /// Everybody can see a unit's settings and a process's arguments, so the
    /// environment comes in a file.
    const START: &str = r#". "$0" && exec "$@""#;

    pub fn start(program: &Program, output: PipeWriter) -> io::Result<Running> {
        let unit = format!("{}.service", program.unit);
        let environment = write_environment(program)?;
        let mut command = Command::new("systemd-run");
        command
            .args(["--quiet", "--collect", "--wait", "--pipe"])
            .arg(format!("--unit={unit}"))
            .arg("--description=Outpost task")
            // What it leaves running is left alone.
            .arg("--property=KillMode=process")
            .arg(format!(
                "--property=WorkingDirectory={}",
                program.directory.display()
            ))
            .args(["--", "/bin/sh", "-c", START])
            .arg(environment)
            .arg(&program.program)
            .args(&program.arguments)
            .stdin(Stdio::null())
            .stderr(output.try_clone()?)
            .stdout(output)
            .kill_on_drop(true);
        let child = command.spawn()?;
        drop(command);
        Ok(Running {
            child,
            group: Some(Group::Unit(unit)),
            guard: None,
        })
    }

    pub fn write_environment(program: &Program) -> io::Result<std::path::PathBuf> {
        let path = program.private.join("environment");
        std::fs::write(&path, script(&program.environment))?;
        Ok(path)
    }

    fn script(environment: &[(String, String)]) -> String {
        let mut text = String::new();
        // A system unit has none.
        if Path::new("/root").is_dir() {
            text.push_str(": \"${HOME:=/root}\"\nexport HOME\n");
        }
        for (name, value) in environment {
            text.push_str(&format!(
                "export {name}='{}'\n",
                value.replace('\'', r"'\''")
            ));
        }
        text
    }

    #[cfg(test)]
    mod tests {
        #![allow(clippy::unwrap_used)]

        #[test]
        fn a_shell_reads_any_value_as_it_is() {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("environment");
            let value = "it's \"$HOME\" `id`\n\\ \u{e9}'";
            std::fs::write(&file, super::script(&[("X".into(), value.into())])).unwrap();
            let out = std::process::Command::new("/bin/sh")
                .args(["-c", super::START])
                .arg(&file)
                .args(["/bin/sh", "-c", "printf %s \"$X\""])
                .output()
                .unwrap();
            assert_eq!(String::from_utf8(out.stdout).unwrap(), value);
        }

        /// Only as root under systemd, also from within the agent's sandbox:
        /// see `ci/agent-test.sh`, which runs real scripts that way.
        #[tokio::test]
        async fn a_unit_is_outside_the_sandbox_and_ends_as_a_whole() {
            use super::super::super::Contained;

            if !super::super::has_units() {
                return;
            }
            let dir = tempfile::tempdir().unwrap();
            let script = |text: &str, n: u32| super::Program {
                program: "/bin/sh".into(),
                arguments: vec!["-c".into(), text.into()],
                environment: vec![("X".into(), "it's".into())],
                directory: "/".into(),
                unit: format!("outpost-test-{}-{n}", std::process::id()),
                private: dir.path().to_owned(),
            };
            let text = "touch /usr/probe && rm /usr/probe && echo \"$X $HOME\"; echo e >&2; exit 5";
            let mut c = Contained::start(&script(text, 1)).unwrap();
            assert_eq!(c.wait().await.unwrap(), 5);
            let mut printed = Vec::new();
            while let Some(piece) = c.output.recv().await {
                printed.extend(piece);
            }
            assert_eq!(String::from_utf8(printed).unwrap(), "it's /root\ne\n");

            let nested = "(while :; do echo tick; sleep 0.1; done) & setsid sleep 60 & sleep 60";
            let mut c = Contained::start(&script(nested, 2)).unwrap();
            assert!(c.output.recv().await.is_some());
            c.end().await;
            while c.output.recv().await.is_some() {}
            // Ended before it has really begun.
            let mut c = Contained::start(&script(nested, 3)).unwrap();
            c.end().await;
            while c.output.recv().await.is_some() {}
        }
    }
}
