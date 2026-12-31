// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Keeps a worker running, and tries out its next version.

use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use service::Service;
#[cfg(target_os = "linux")]
use service::contained::{end_unit, has_units};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStdout, Command},
    sync::watch,
    time::{sleep, timeout},
};
use update::{Kind, Memory, staged, swap};

use crate::{RESTART, log::Log};

/// What a worker says on its standard output.
pub const CONNECTED: &str = "connected";
/// Followed by the version waiting at [`staged`].
pub const UPDATE: &str = "update ";

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// A new version has this long to complete a handshake.
    pub trial: Duration,
    /// A worker that is told to end has this long to do so.
    pub ending: Duration,
    /// Between two workers, when one ended by itself.
    pub pause: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            trial: Duration::from_secs(120),
            ending: Duration::from_secs(10),
            pause: Duration::from_secs(5),
        }
    }
}

pub struct Supervisor {
    pub program: PathBuf,
    pub arguments: Vec<String>,
    pub memory: Memory,
    pub log: Log,
    pub limits: Limits,
    /// Its workers run outside of this service's sandbox, where it has one.
    /// Only systemd has them.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub outside_of: Option<Service>,
}

/// A running worker. It ends with this process: its standard input does.
struct Worker {
    child: Child,
    lines: Lines<BufReader<ChildStdout>>,
}

/// What happened to a worker.
enum News {
    Connected,
    Update(String),
    Ended(String),
}

async fn stopped(stop: &mut watch::Receiver<bool>) {
    // Without a sender nobody is left who could ask for more.
    let _ = stop.wait_for(|s| *s).await;
}

impl Supervisor {
    /// Runs until `stop` is true (0) or a new version is in place and wants
    /// to be started ([`RESTART`]).
    pub async fn run(&self, mut stop: watch::Receiver<bool>) -> u8 {
        loop {
            let mut worker = match self.start(&self.program) {
                Ok(worker) => worker,
                Err(e) => {
                    tracing::error!(error = %e, "the agent does not start");
                    tokio::select! {
                        () = stopped(&mut stop) => return 0,
                        () = sleep(self.limits.pause) => continue,
                    }
                }
            };
            let version = loop {
                tokio::select! {
                    () = stopped(&mut stop) => {
                        self.end(worker).await;
                        return 0;
                    }
                    news = worker.news() => match news {
                        News::Connected => {}
                        News::Update(version) => break Some(version),
                        News::Ended(how) => {
                            tracing::error!(how, "the agent ended; starting it again");
                            break None;
                        }
                    }
                }
            };
            self.end(worker).await;
            match version {
                Some(version) => {
                    tokio::select! {
                        () = stopped(&mut stop) => return 0,
                        updated = self.try_out(&version) => if updated {
                            return RESTART;
                        }
                    }
                }
                None => tokio::select! {
                    () = stopped(&mut stop) => return 0,
                    () = sleep(self.limits.pause) => {}
                },
            }
        }
    }

    /// Runs the staged version from where it is. It takes the old one's place
    /// only once it has connected; until then a crash or a power failure
    /// leaves the old one to be started.
    async fn try_out(&self, version: &str) -> bool {
        tracing::info!(version, "trying out a new version");
        let new = staged(&self.program);
        let trial = async {
            let mut worker = self.start(&new).map_err(|e| e.to_string())?;
            let connected = async {
                loop {
                    match worker.news().await {
                        News::Connected => return Ok(()),
                        News::Update(_) => {}
                        News::Ended(how) => return Err(format!("it ended: {how}")),
                    }
                }
            };
            let result = timeout(self.limits.trial, connected)
                .await
                .unwrap_or_else(|_| {
                    Err(format!(
                        "it did not connect within {} seconds",
                        self.limits.trial.as_secs()
                    ))
                });
            self.end(worker).await;
            result
        };
        let result = trial.await.and_then(|()| {
            swap(&self.program).map_err(|e| format!("replacing the old version: {e}"))
        });
        match result {
            Ok(()) => {
                tracing::info!(version, "updated");
                true
            }
            Err(reason) => {
                tracing::error!(version, reason, "back to the old version");
                if let Err(e) = self.memory.problem(Kind::RolledBack, version, &reason) {
                    tracing::warn!(error = %e, "cannot note the failed update");
                }
                let _ = std::fs::remove_file(new);
                false
            }
        }
    }

    /// What starts `program`, but for its arguments.
    fn command(&self, program: &Path) -> Command {
        #[cfg(target_os = "linux")]
        if let Some(service) = self.outside_of
            && has_units()
        {
            return outside(&service, program);
        }
        Command::new(program)
    }

    fn start(&self, program: &Path) -> std::io::Result<Worker> {
        let mut command = self.command(program);
        command
            .args(&self.arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // No console window of its own.
        #[cfg(windows)]
        command.creation_flags(0x0800_0000);
        let mut child = command.spawn()?;
        let missing = || std::io::Error::other("no pipe to the worker");
        let mut errors = child.stderr.take().ok_or_else(missing)?;
        let mut log = self.log.clone();
        tokio::spawn(async move {
            let mut part = vec![0; 8192];
            while let Ok(n @ 1..) = errors.read(&mut part).await {
                let _ = std::io::Write::write_all(&mut log, &part[..n]);
            }
        });
        let output = child.stdout.take().ok_or_else(missing)?;
        Ok(Worker {
            child,
            lines: BufReader::new(output).lines(),
        })
    }

    /// Asks a worker to end, and sees that it does.
    async fn end(&self, mut worker: Worker) {
        if let Some(mut input) = worker.child.stdin.take() {
            let _ = input.shutdown().await;
        }
        if timeout(self.limits.ending, worker.child.wait())
            .await
            .is_err()
        {
            tracing::warn!("the agent did not end in time");
            #[cfg(target_os = "linux")]
            if let Some(service) = self.outside_of.filter(|_| has_units()) {
                end_unit(&unit(&service));
            }
            let _ = worker.child.kill().await;
        }
    }
}

/// The unit a worker has outside of its service's.
#[cfg(target_os = "linux")]
fn unit(service: &Service) -> String {
    format!("{}-worker.service", service.program)
}

/// Starts a program by systemd itself, in a unit that ends with the service at
/// the latest. An agent that is installed already gets this with an update,
/// which does not touch its unit file.
#[cfg(target_os = "linux")]
fn outside(service: &Service, program: &Path) -> Command {
    // Only what reaching the whole system does not need is still kept from it.
    const KEPT: [&str; 7] = [
        "ProtectKernelModules=yes",
        "ProtectKernelLogs=yes",
        "ProtectClock=yes",
        "RestrictRealtime=yes",
        "LockPersonality=yes",
        "SystemCallArchitectures=native",
        "UMask=0022",
    ];
    // One that hangs would keep the name.
    end_unit(&unit(service));
    let mut command = Command::new("systemd-run");
    command
        .args(["--quiet", "--collect", "--wait", "--pipe"])
        .arg(format!("--unit={}", unit(service)))
        .arg("--description=Outpost remote desktop sessions")
        .arg(format!("--property=BindsTo={}.service", service.program));
    for property in KEPT {
        command.arg(format!("--property={property}"));
    }
    if let Ok(directory) = std::env::current_dir() {
        command.arg(format!(
            "--property=WorkingDirectory={}",
            directory.display()
        ));
    }
    // Its log and what else it is told that way.
    for (name, value) in std::env::vars() {
        if name.starts_with("OUTPOST_") {
            command.arg(format!("--setenv={name}={value}"));
        }
    }
    command.arg("--").arg(program);
    command
}

impl Worker {
    async fn news(&mut self) -> News {
        loop {
            match self.lines.next_line().await {
                Ok(Some(line)) => {
                    if line == CONNECTED {
                        return News::Connected;
                    }
                    if let Some(version) = line.strip_prefix(UPDATE) {
                        return News::Update(version.to_owned());
                    }
                }
                Ok(None) | Err(_) => {
                    let how = match self.child.wait().await {
                        Ok(status) => status.to_string(),
                        Err(e) => e.to_string(),
                    };
                    return News::Ended(how);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::{fs, time::Instant};

    use super::*;

    fn behavior_of(program: &Path) -> PathBuf {
        let mut name = program.as_os_str().to_owned();
        name.push(".behavior");
        name.into()
    }

    /// Not a test: what the tests below run as a worker. This test program is
    /// copied for each version, and a file beside it says how it behaves.
    #[test]
    fn worker() {
        let me = std::env::current_exe().unwrap();
        let Ok(behavior) = fs::read_to_string(behavior_of(&me)) else {
            return;
        };
        let started = me.with_file_name("started");
        let before = fs::read_to_string(&started).unwrap_or_default();
        fs::write(&started, format!("{before}{behavior}\n")).unwrap();
        // The test harness has begun a line of its own.
        println!();
        match behavior.as_str() {
            "good" => println!("{CONNECTED}"),
            "silent" => {}
            "crashing" => std::process::exit(9),
            // It leaves a version that failed alone, as the real one does.
            "updating" if !staged(&me).exists() => println!("{CONNECTED}"),
            "updating" => println!("{CONNECTED}\n{UPDATE}2.0.0"),
            other => panic!("{other}"),
        }
        let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
        // Whoever ignores the end is ended.
        if behavior == "silent" {
            std::thread::sleep(Duration::from_secs(60));
        }
    }

    struct Bed {
        dir: tempfile::TempDir,
        supervisor: Supervisor,
    }

    fn put(program: &Path, behavior: &str) {
        fs::copy(std::env::current_exe().unwrap(), program).unwrap();
        fs::write(behavior_of(program), behavior).unwrap();
    }

    fn bed(behavior: &str, next: &str) -> Bed {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join(service::executable("agent"));
        put(&program, behavior);
        put(&staged(&program), next);
        Bed {
            supervisor: Supervisor {
                program,
                arguments: ["supervisor::tests::worker", "--exact", "--nocapture"]
                    .map(str::to_owned)
                    .to_vec(),
                memory: Memory(dir.path().join("memory.json")),
                log: Log::in_file(dir.path().join("log")),
                limits: Limits {
                    trial: Duration::from_secs(3),
                    ending: Duration::from_millis(300),
                    pause: Duration::from_millis(50),
                },
                outside_of: None,
            },
            dir,
        }
    }

    impl Bed {
        fn started(&self) -> Vec<String> {
            fs::read_to_string(self.dir.path().join("started"))
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect()
        }

        /// Runs until `workers` workers were started, then stops.
        async fn run_until(&self, workers: usize) -> u8 {
            let (stop, stopped) = watch::channel(false);
            let watching = async {
                let began = Instant::now();
                while self.started().len() < workers {
                    assert!(
                        began.elapsed() < Duration::from_secs(20),
                        "{:?}",
                        self.started()
                    );
                    sleep(Duration::from_millis(20)).await;
                }
                sleep(Duration::from_millis(100)).await;
                stop.send_replace(true);
                std::future::pending::<()>().await;
            };
            tokio::select! {
                code = self.supervisor.run(stopped) => code,
                () = watching => unreachable!(),
            }
        }
    }

    #[tokio::test]
    async fn a_worker_that_ends_is_started_again() {
        let bed = bed("crashing", "good");
        assert_eq!(bed.run_until(3).await, 0);
        assert!(bed.started().iter().all(|b| b == "crashing"));
    }

    #[tokio::test]
    async fn a_new_version_that_connects_takes_over() {
        let bed = bed("updating", "good");
        // The behaviors stay with their paths: the swap moves only programs.
        assert_eq!(bed.run_until(99).await, RESTART);
        assert_eq!(bed.started(), ["updating", "good"]);
        assert!(!staged(&bed.supervisor.program).exists());
        assert!(update::kept(&bed.supervisor.program).exists());
        assert!(!bed.supervisor.memory.failed_recently("2.0.0"));
    }

    #[tokio::test]
    async fn a_new_version_that_does_not_connect_is_rolled_back() {
        for (next, reason) in [("silent", "within 3 seconds"), ("crashing", "it ended")] {
            let bed = bed("updating", next);
            assert_eq!(bed.run_until(3).await, 0);
            assert_eq!(bed.started(), ["updating", next, "updating"]);
            assert!(!staged(&bed.supervisor.program).exists());
            let problem = bed.supervisor.memory.take_unreported().unwrap().unwrap();
            assert_eq!(
                (problem.kind, problem.version.as_str()),
                (Kind::RolledBack, "2.0.0")
            );
            assert!(problem.reason.contains(reason), "{}", problem.reason);
        }
    }

    #[tokio::test]
    async fn a_new_version_that_is_no_program_is_rolled_back() {
        let bed = bed("updating", "good");
        fs::write(staged(&bed.supervisor.program), "not a program").unwrap();
        assert_eq!(bed.run_until(2).await, 0);
        assert_eq!(bed.started(), ["updating", "updating"]);
        assert!(bed.supervisor.memory.failed_recently("2.0.0"));
    }
}
