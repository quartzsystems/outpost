// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Which runs this device knows of, on disk: what makes each of them start
//! once at most.
//!
//! One file that grows by a line for everything that becomes of a run, and is
//! written anew when it is opened. What a run is to do has a file of its own
//! until it starts.

use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use wire::{RunState, run_state::Kind};

/// Runs are remembered for this long after they ended. A job is signed for
/// minutes, so an older one is refused in any case.
const REMEMBERED: i64 = 90 * 86_400;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum State {
    /// It will be run.
    Held,
    /// Written before it was started: never start it again.
    Started,
    /// The device is to be restarted then, in milliseconds since 1970, or
    /// that has begun.
    Restart { due: i64, begun: bool },
    Ended {
        kind: i32,
        exit_code: Option<i32>,
        reason: String,
        output_bytes: u64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Line {
    run: String,
    /// In milliseconds since 1970.
    at: i64,
    #[serde(flatten)]
    state: State,
}

pub struct Records {
    directory: PathBuf,
    runs: HashMap<String, (i64, State)>,
}

/// What there was when the records were opened.
pub struct Opened {
    pub records: Records,
    /// Runs that were held, in order.
    pub held: Vec<String>,
    /// Those that had started and not ended.
    pub started: Vec<String>,
    /// Those that restart the device: when that was noted, when it is due,
    /// and whether it had begun.
    pub restarts: Vec<(String, i64, i64, bool)>,
}

/// Run ids become file names.
pub fn is_id(run: &str) -> bool {
    (1..=36).contains(&run.len()) && run.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
}

impl Records {
    /// Reads what is in the directory.
    pub fn open(directory: PathBuf, now: i64) -> io::Result<Opened> {
        fs::create_dir_all(&directory)?;
        let mut order = Vec::new();
        let mut runs = HashMap::new();
        let text = match fs::read(directory.join("runs")) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e),
        };
        // One that is torn was not on the disk when its run went on.
        for line in text.lines().filter_map(|l| serde_json::from_str(l).ok()) {
            let Line { run, at, state } = line;
            if runs.insert(run.clone(), (at, state)).is_none() {
                order.push(run);
            }
        }
        runs.retain(|_, (at, state)| {
            !matches!(state, State::Ended { .. }) || *at > now - REMEMBERED * 1000
        });
        order.retain(|run| runs.contains_key(run));
        let records = Self { directory, runs };
        let mut anew = String::new();
        for run in &order {
            if let Some((at, state)) = records.runs.get(run) {
                anew.push_str(&line(run, *at, state)?);
            }
        }
        link::write_private(&records.file(), anew.as_bytes())?;
        let (mut held, mut started, mut restarts) = (Vec::new(), Vec::new(), Vec::new());
        for run in order {
            match records.runs.get(&run) {
                Some((_, State::Held)) => held.push(run),
                Some((_, State::Started)) => started.push(run),
                Some((at, State::Restart { due, begun })) => {
                    restarts.push((run, *at, *due, *begun));
                }
                _ => {}
            }
        }
        Ok(Opened {
            records,
            held,
            started,
            restarts,
        })
    }

    fn file(&self) -> PathBuf {
        self.directory.join("runs")
    }

    fn job(&self, run: &str) -> PathBuf {
        self.directory.join(format!("{run}.job"))
    }

    pub fn get(&self, run: &str) -> Option<&State> {
        self.runs.get(run).map(|(_, state)| state)
    }

    /// Notes something. It is on the disk when this returns, or an error is.
    pub fn note(&mut self, run: &str, now: i64, state: State) -> io::Result<()> {
        let written = (|| {
            let mut file = OpenOptions::new().append(true).open(self.file())?;
            let end = file.metadata()?.len();
            let line = line(run, now, &state)?;
            file.write_all(line.as_bytes())
                .and_then(|()| file.sync_data())
                .inspect_err(|_| {
                    // Half a line would spoil the next one.
                    let _ = file.set_len(end);
                })
        })();
        if written.is_ok() || matches!(state, State::Ended { .. }) {
            if !matches!(state, State::Held) {
                let _ = fs::remove_file(self.job(run));
            }
            self.runs.insert(run.to_owned(), (now, state));
        }
        written
    }

    /// Keeps a run with what it is to do.
    pub fn hold(&mut self, run: &str, now: i64, content: &[u8]) -> io::Result<()> {
        link::write_private(&self.job(run), content)?;
        sync_directory(&self.directory)?;
        self.note(run, now, State::Held)
    }

    pub fn content(&self, run: &str) -> io::Result<Vec<u8>> {
        fs::read(self.job(run))
    }

    /// What the server is to hear of a run it asks about.
    pub fn report(&self, run: &str) -> Option<RunState> {
        let (at_ms, state) = self.runs.get(run)?;
        let mut report = RunState {
            run_id: run.to_owned(),
            at_ms: *at_ms,
            ..RunState::default()
        };
        match state {
            State::Held => report.kind = Kind::Held.into(),
            State::Started | State::Restart { .. } => report.kind = Kind::Started.into(),
            State::Ended {
                kind,
                exit_code,
                reason,
                output_bytes,
            } => {
                report.kind = *kind;
                report.exit_code = *exit_code;
                report.reason.clone_from(reason);
                report.output_bytes = *output_bytes;
            }
        }
        Some(report)
    }
}

fn line(run: &str, at: i64, state: &State) -> io::Result<String> {
    let line = Line {
        run: run.to_owned(),
        at,
        state: state.clone(),
    };
    Ok(serde_json::to_string(&line)? + "\n")
}

/// A new file is there after a power failure only once its directory is
/// written, too. Windows does so by itself.
fn sync_directory(directory: &Path) -> io::Result<()> {
    if cfg!(unix) {
        File::open(directory)?.sync_all()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    const DAY: i64 = 86_400_000;

    fn open(path: PathBuf, now: i64) -> (Records, Vec<String>, Vec<String>) {
        let o = Records::open(path, now).unwrap();
        (o.records, o.held, o.started)
    }

    fn ended() -> State {
        State::Ended {
            kind: Kind::Failed.into(),
            exit_code: Some(3),
            reason: "why \"not\"\n".into(),
            output_bytes: 9,
        }
    }

    #[test]
    fn what_became_of_runs_is_known_after_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tasks");
        let (mut r, held, started) = open(path.clone(), DAY);
        assert!(held.is_empty() && started.is_empty());
        for run in ["a1", "a2", "a3", "a4"] {
            r.hold(run, DAY, run.as_bytes()).unwrap();
        }
        r.note("a2", DAY, State::Started).unwrap();
        r.note("a3", DAY, State::Started).unwrap();
        r.note("a3", DAY, ended()).unwrap();
        // What it was to do may hold secrets, and is not needed again.
        assert!(r.content("a2").is_err() && r.content("a3").is_err());

        // The power fails in the middle of a line.
        let file = path.join("runs");
        let mut text = fs::read_to_string(&file).unwrap();
        text.push_str("{\"run\":\"a1\",\"at\":1,\"sta");
        fs::write(&file, text).unwrap();
        let (mut r, held, started) = open(path.clone(), DAY);
        assert_eq!(
            (held, started),
            (vec!["a1".into(), "a4".into()], vec!["a2".into()])
        );
        assert_eq!(r.content("a1").unwrap(), b"a1");
        r.note("a1", DAY, State::Started).unwrap();
        let report = r.report("a3").unwrap();
        assert_eq!((report.kind(), report.exit_code), (Kind::Failed, Some(3)));
        assert_eq!(report.reason, "why \"not\"\n");

        // Long after, what has ended is forgotten, and nothing else.
        let (r, held, started) = open(path, 200 * DAY);
        assert_eq!((held.len(), started.len()), (1, 2));
        assert_eq!(r.get("a3"), None);
    }

    #[test]
    fn without_a_disk_nothing_counts_as_started() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tasks");
        let (mut r, ..) = open(path.clone(), 0);
        r.hold("a1", 0, b"x").unwrap();
        fs::remove_dir_all(&path).unwrap();
        assert!(r.note("a1", 0, State::Started).is_err());
        assert_eq!(r.get("a1"), Some(&State::Held));
        assert!(is_id("0190a0a0-0000-7000-8000-000000000001"));
        assert!(!is_id("../x") && !is_id("") && !is_id(&"a".repeat(37)));
    }
}
