// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Running scripts with the system's shells.

use std::{
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use service::contained::{Contained, Program};
use task::{Directives, Ended, Exit, Host, MAX_VALUE_BYTES, Mask, Script, Shell, System};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokio::{
    sync::mpsc,
    time::{Instant, sleep, sleep_until, timeout},
};

use crate::output::{Decoder, Printer};

/// What a script printed last is still on its way when it has ended.
const QUIET: Duration = Duration::from_millis(250);
/// What it left running may print for ever.
const AFTERWARDS: Duration = Duration::from_secs(5);

pub const fn this_system() -> System {
    if cfg!(windows) {
        System::Windows
    } else if cfg!(target_os = "macos") {
        System::Macos
    } else {
        System::Linux
    }
}

/// A directory for one run's scripts, gone with it.
pub struct Private(PathBuf);

impl Private {
    pub fn new(path: PathBuf) -> io::Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().mode(0o700).create(&path)?;
        }
        // Inherits from the one it is in.
        #[cfg(windows)]
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Private {
    fn drop(&mut self) {
        // What a script left running may keep its file open; the next start
        // of the agent tries again.
        if let Err(e) = fs::remove_dir_all(&self.0) {
            tracing::warn!(error = %e, "cannot remove a script");
        }
    }
}

/// Runs the scripts of one run.
pub struct Shells {
    pub run: String,
    pub directory: Private,
    pub printer: Printer,
    pub secrets: Vec<String>,
    /// Lines may set variables.
    pub directives: bool,
    count: u32,
    current: Option<Contained>,
}

impl Shells {
    pub fn new(
        run: &str,
        directory: Private,
        printer: Printer,
        secrets: Vec<String>,
        directives: bool,
    ) -> Self {
        Self {
            run: run.to_owned(),
            directory,
            printer,
            secrets,
            directives,
            count: 0,
            current: None,
        }
    }

    /// Ends the script that runs, if one does, with everything it started.
    pub async fn end(&mut self) {
        if let Some(mut current) = self.current.take() {
            current.end().await;
        }
    }

    pub fn mask(&self, text: &str) -> String {
        Mask::new(self.secrets.iter().cloned()).whole(text)
    }

    fn program(&self, script: &Script<'_>) -> io::Result<Program> {
        let (extension, text) = match script.shell {
            Shell::Bash => ("sh", script.text.replace("\r\n", "\n")),
            // Labels are not found without a whole end of line before them.
            Shell::Batch => (
                "cmd",
                script.text.replace("\r\n", "\n").replace('\n', "\r\n") + "\r\n",
            ),
            // Windows PowerShell takes a file without a mark for one in the
            // system's old code page.
            Shell::Powershell => ("ps1", format!("\u{feff}{}", script.text)),
        };
        let file = self.directory.0.join(format!("{}.{extension}", self.count));
        fs::write(&file, text)?;
        let mut program = shell(script.shell, &file);
        program
            .environment
            .extend(script.environment.iter().cloned());
        program.unit = format!("outpost-task-{}-{}", self.run, self.count);
        program.private.clone_from(&self.directory.0);
        Ok(program)
    }

    async fn go(&mut self, script: &Script<'_>) -> io::Result<Ended> {
        self.end().await;
        self.count += 1;
        let program = self.program(script)?;
        let mut started = Contained::start(&program)?;
        let (_, nothing) = mpsc::channel(1);
        let mut output = std::mem::replace(&mut started.output, nothing);
        let running = self.current.insert(started);
        let mut reading = Reading::new(&self.printer, script.row, &self.secrets, self.directives);
        let limit = script
            .timeout
            .map(|s| Instant::now() + Duration::from_secs(s.into()));
        let exit = loop {
            tokio::select! {
                biased;
                () = until(limit) => {
                    running.end().await;
                    break Exit::TimedOut;
                }
                code = running.wait() => break Exit::Code(code?),
                Some(piece) = output.recv() => reading.push(&piece),
            }
        };
        let latest = Instant::now() + AFTERWARDS;
        while Instant::now() < latest
            && let Ok(Some(piece)) = timeout(QUIET, output.recv()).await
        {
            reading.push(&piece);
        }
        if exit != Exit::TimedOut {
            running.release();
        }
        self.current = None;
        Ok(reading.finish(exit))
    }
}

async fn until(limit: Option<Instant>) {
    match limit {
        Some(at) => sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// One script's output.
struct Reading<'a> {
    printer: &'a Printer,
    row: &'a str,
    decoder: Decoder,
    directives: Option<Directives>,
    mask: Mask,
    /// Its start, for variables.
    start: String,
}

impl<'a> Reading<'a> {
    fn new(printer: &'a Printer, row: &'a str, secrets: &[String], directives: bool) -> Self {
        Self {
            printer,
            row,
            decoder: Decoder::default(),
            directives: directives.then(Directives::default),
            mask: Mask::new(secrets.iter().cloned()),
            start: String::new(),
        }
    }

    fn push(&mut self, bytes: &[u8]) {
        let text = self.decoder.push(bytes);
        self.text(text);
    }

    fn text(&mut self, text: String) {
        let text = match &mut self.directives {
            Some(d) => d.push(&text),
            None => text,
        };
        self.print(&text);
    }

    fn print(&mut self, text: &str) {
        let room = MAX_VALUE_BYTES.saturating_sub(self.start.len());
        self.start.push_str(task::shorten(text, room));
        self.printer.print(self.row, &self.mask.push(text));
    }

    fn finish(mut self, exit: Exit) -> Ended {
        let rest = self.decoder.finish();
        self.text(rest);
        let mut set = Vec::new();
        if let Some(mut directives) = self.directives.take() {
            let rest = directives.finish();
            self.print(&rest);
            set = directives.set;
        }
        self.printer.print(self.row, &self.mask.finish());
        Ended {
            exit,
            output: self.start,
            set,
        }
    }
}

impl Host for Shells {
    async fn run(&mut self, script: Script<'_>) -> Ended {
        self.go(&script).await.unwrap_or_else(|e| Ended {
            exit: Exit::Failed(e.to_string()),
            output: String::new(),
            set: Vec::new(),
        })
    }

    async fn log(&mut self, row: &str, line: &str) {
        self.printer.print(row, &(self.mask(line) + "\n"));
    }

    async fn wait(&mut self, seconds: u32) {
        sleep(Duration::from_secs(seconds.into())).await;
    }

    async fn breathe(&mut self) {
        tokio::task::yield_now().await;
    }

    fn now(&self) -> String {
        OffsetDateTime::now_utc()
            .replace_nanosecond(0)
            .ok()
            .and_then(|t| t.format(&Rfc3339).ok())
            .unwrap_or_default()
    }
}

/// How a shell runs a file.
#[cfg(windows)]
fn shell(shell: Shell, file: &Path) -> Program {
    let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let file = file.display();
    // By way of cmd.exe, which sets the console to UTF-8 for both of them.
    let command = match shell {
        Shell::Powershell => format!(
            "\"{system}\\System32\\WindowsPowerShell\\v1.0\\powershell.exe\" -NoLogo -NoProfile \
             -NonInteractive -ExecutionPolicy Bypass -File \"{file}\""
        ),
        _ => format!("call \"{file}\""),
    };
    Program {
        program: format!(r"{system}\System32\cmd.exe").into(),
        raw: format!("/d /q /s /c \"chcp 65001>nul & {command}\""),
        directory: std::env::temp_dir(),
        ..Program::default()
    }
}

#[cfg(unix)]
fn shell(_: Shell, file: &Path) -> Program {
    let bash = ["/bin/bash", "/usr/bin/bash"]
        .into_iter()
        .find(|p| Path::new(p).exists());
    let mut environment = Vec::new();
    if cfg!(target_os = "macos") {
        // launchd starts daemons with next to nothing.
        if std::env::var_os("HOME").is_none() {
            environment.push(("HOME".into(), "/var/root".into()));
        }
        environment.push((
            "PATH".into(),
            "/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin".into(),
        ));
    }
    Program {
        program: bash.unwrap_or("/bin/sh").into(),
        arguments: vec![file.display().to_string()],
        directory: "/".into(),
        environment,
        ..Program::default()
    }
}
