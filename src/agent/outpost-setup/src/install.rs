// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! `outpost-setup install`.

use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use link::Identity;
use service::{Places, SERVICES, State};
use update::Memory;

use crate::{
    Doing, Failure, Voice, agents,
    args::{Options, from_file_name},
    enroll, places,
};

/// For both agents to connect once they were started.
const CONNECT_LIMIT: Duration = Duration::from_secs(90);

pub async fn run(options: &Options, voice: Voice, to: &Places) -> Result<(), Failure> {
    let before = Before::look(to)?;
    let wanted = source(options, voice, before.identity.is_some())?;
    let agents = agents()?;

    // Everything that can fail without touching the device comes first.
    if let Some((url, _)) = &wanted {
        voice.say(&format!("Connecting to {url}"));
        enroll::reach(url).await?;
    }
    let undo = Undo {
        to,
        before,
        silent: voice.silent,
        done: false,
    };
    places::prepare(to)?;
    for service in SERVICES {
        service.stop()?;
    }
    let identity = identify(&undo.before, wanted, voice).await?;
    identity.save(&to.identity())?;
    undo.set_aside()?;

    for (service, program) in SERVICES.iter().zip(&agents) {
        let path = to.program(service);
        places::put_program(&path, program).doing(format!("writing {}", path.display()))?;
    }
    let me = std::env::current_exe()
        .and_then(fs::read)
        .doing("reading this installer")?;
    let setup = to.programs.join(service::executable("outpost-setup"));
    places::put_program(&setup, &me).doing(format!("writing {}", setup.display()))?;
    for service in SERVICES {
        memory(to, service.program)
            .forget_connection()
            .doing("preparing the agents")?;
        service.install(to)?;
        service.start()?;
    }
    voice.say("Waiting for both agents to connect");
    connected(to).await?;
    #[cfg(windows)]
    {
        let bytes = me.len() + agents.iter().map(Vec::len).sum::<usize>();
        places::list(to, u32::try_from(bytes / 1024).unwrap_or(0))
            .doing("listing the installed app")?;
    }
    undo.finish();
    voice.say("This device is connected to Outpost.");
    if cfg!(target_os = "macos") && release::MACOS_SESSIONS {
        voice.say(
            "For remote desktop, somebody at this Mac has to allow outpost-remote-agent in System \
             Settings, under Privacy & Security: in Screen Recording, and in Accessibility.",
        );
    }
    Ok(())
}

fn memory(to: &Places, program: &str) -> Memory {
    Memory(to.state.join(format!("{program}.json")))
}

/// The server and token, from the first place that has them. `None` keeps
/// the identity the device has.
fn source(
    options: &Options,
    voice: Voice,
    enrolled: bool,
) -> Result<Option<(String, String)>, Failure> {
    match (&options.url, &options.token) {
        (Some(url), Some(token)) => return Ok(Some((url.trim().to_owned(), token.clone()))),
        (None, None) => {}
        _ => return Err(Failure::new("--url and --token belong together")),
    }
    let me = std::env::current_exe().doing("finding this program's name")?;
    if let Some(found) = me.file_name().and_then(from_file_name) {
        return Ok(Some(found));
    }
    if enrolled {
        return Ok(None);
    }
    if !voice.can_ask() {
        return Err(Failure::new(
            "no server given: use --url and --token, or download the installer from Outpost",
        ));
    }
    let mut url = voice.ask("Address of your Outpost server:")?;
    if !url.contains("://") {
        url = format!("https://{url}");
    }
    Ok(Some((url, voice.ask("Enrollment token:")?)))
}

/// The identity to install: the one the device has as long as its server
/// accepts it, or a new one.
async fn identify(
    before: &Before,
    wanted: Option<(String, String)>,
    voice: Voice,
) -> Result<Identity, Failure> {
    let kept = match &before.identity {
        Some(text) => Identity::parse(text).ok(),
        None => None,
    };
    let Some((url, token)) = wanted else {
        return kept.ok_or_else(|| {
            Failure::new("the device's identity is damaged: install with --url and --token")
        });
    };
    if let Some(identity) = kept
        && signing::host_of(&identity.server_url) == signing::host_of(&url)
    {
        match link::probe(&identity, release::VERSION).await {
            Ok(()) => {
                voice.say("This device is already enrolled; it keeps its identity.");
                return Ok(identity);
            }
            // The server no longer knows it by this key.
            Err(link::Error::Closed(wire::close::REVOKED | wire::close::REFUSED)) => {}
            Err(e) => return Err(e.into()),
        }
    }
    let identity = enroll::enroll(&url, &token).await?;
    voice.say("Enrolled");
    Ok(identity)
}

/// Waits until both agents have connected.
async fn connected(to: &Places) -> Result<(), Failure> {
    let began = Instant::now();
    loop {
        let missing: Vec<&str> = SERVICES
            .iter()
            .map(|s| s.program)
            .filter(|p| memory(to, p).last_connected().is_none())
            .collect();
        if missing.is_empty() {
            return Ok(());
        }
        if began.elapsed() > CONNECT_LIMIT {
            let log = if cfg!(target_os = "linux") {
                format!("journalctl -u {}", missing[0])
            } else {
                to.state
                    .join(format!("{}.log", missing[0]))
                    .display()
                    .to_string()
            };
            let why = last_warning(&to.state.join(format!("{}.log", missing[0])));
            return Err(Failure::new(format!(
                "{} did not connect within {} seconds{} (see {log})",
                missing.join(" and "),
                CONNECT_LIMIT.as_secs(),
                why.map(|w| format!(": {w}")).unwrap_or_default(),
            )));
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// The reason in the last line of a log that has one. The log is gone once
/// the installation has been undone.
fn last_warning(log: &Path) -> Option<String> {
    let text = fs::read_to_string(log).ok()?;
    let line = text.lines().rev().find(|l| l.contains("error="))?;
    Some(line.split_once("error=")?.1.to_owned())
}

/// What was there before.
struct Before {
    /// The contents of `device.toml`.
    identity: Option<String>,
    /// Which services existed, in the order of [`SERVICES`].
    services: [bool; 2],
    /// Directories that did not exist.
    new_directories: Vec<PathBuf>,
}

impl Before {
    fn look(to: &Places) -> Result<Self, Failure> {
        let exists = |s: &service::Service| Ok::<_, Failure>(s.state()? != State::Missing);
        Ok(Self {
            identity: fs::read_to_string(to.identity()).ok(),
            services: [exists(&SERVICES[0])?, exists(&SERVICES[1])?],
            new_directories: to
                .directories()
                .into_iter()
                .filter(|d| !d.exists())
                .map(Path::to_path_buf)
                .collect(),
        })
    }
}

/// Puts everything back as it was, unless the installation succeeds.
struct Undo<'a> {
    to: &'a Places,
    before: Before,
    silent: bool,
    done: bool,
}

/// Where the program at `path` waits in case it is needed again.
fn aside(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".before");
    name.into()
}

impl Undo<'_> {
    fn programs(&self) -> Vec<PathBuf> {
        let mut all: Vec<_> = SERVICES.iter().map(|s| self.to.program(s)).collect();
        all.push(self.to.programs.join(service::executable("outpost-setup")));
        all
    }

    fn set_aside(&self) -> Result<(), Failure> {
        for path in self.programs().iter().filter(|p| p.exists()) {
            fs::rename(path, aside(path)).doing(format!("replacing {}", path.display()))?;
        }
        Ok(())
    }

    fn finish(mut self) {
        self.done = true;
        for path in self.programs() {
            let _ = fs::remove_file(aside(&path));
        }
    }
}

impl Drop for Undo<'_> {
    /// As far as possible: it tries every step, whatever the others do.
    fn drop(&mut self) {
        if self.done {
            return;
        }
        if !self.silent {
            eprintln!("Undoing the installation");
        }
        for (service, existed) in SERVICES.iter().zip(self.before.services) {
            let _ = if existed {
                service.stop()
            } else {
                service.remove()
            };
        }
        for path in self.programs() {
            let before = aside(&path);
            if before.exists() {
                let _ = fs::rename(before, path);
            } else if !self.before.services[0] {
                let _ = fs::remove_file(path);
            }
        }
        let _ = match &self.before.identity {
            Some(text) => link::write_private(&self.to.identity(), text.as_bytes()),
            None => fs::remove_file(self.to.identity()),
        };
        for (service, existed) in SERVICES.iter().zip(self.before.services) {
            if existed {
                let _ = service.start();
            }
        }
        for dir in &self.before.new_directories {
            let _ = fs::remove_dir_all(dir);
        }
    }
}
