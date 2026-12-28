// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Tasks, and what becomes of them on devices.

use std::{collections::BTreeSet, fmt, str::FromStr};

use task::{Document, MAX_SCRIPT_BYTES, MAX_TIMEOUT, Shell, System};
use time::OffsetDateTime;

use crate::{
    CompanyId, DeviceGroupId, DeviceId, JobId, OsFamily, RunId, SiteId, TaskId, TaskVersionId,
    ValidationError, device::text_enum,
};

pub const MAX_TASK_NAME_CHARS: usize = 100;
pub const MAX_TASK_DESCRIPTION_CHARS: usize = 2000;
/// How long a task may take unless it says otherwise, in seconds.
pub const DEFAULT_TASK_TIMEOUT: u32 = 600;

text_enum!(
    TaskKind("kind") {
        Bash = "bash",
        Batch = "batch",
        Powershell = "powershell",
        /// Built in the Script Editor.
        Editor = "editor",
    }
);

text_enum!(
    /// What became of a job on one device.
    RunStatus("status") {
        /// Waiting for the device to be connected.
        Queued = "queued",
        /// The device has confirmed that it holds it.
        Sent = "sent",
        Running = "running",
        Succeeded = "succeeded",
        Failed = "failed",
        TimedOut = "timed_out",
        Cancelled = "cancelled",
        /// The device did not take it in time.
        Expired = "expired",
        /// Not for this device.
        Skipped = "skipped",
    }
);

impl RunStatus {
    pub const fn is_over(self) -> bool {
        !matches!(self, Self::Queued | Self::Sent | Self::Running)
    }
}

/// The system a task calls what a device calls its family.
pub const fn system_of(family: OsFamily) -> System {
    match family {
        OsFamily::Windows => System::Windows,
        OsFamily::Macos => System::Macos,
        OsFamily::Linux => System::Linux,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskContent {
    Script(Shell, String),
    Editor(Document),
}

impl TaskContent {
    pub const fn kind(&self) -> TaskKind {
        match self {
            Self::Script(Shell::Bash, _) => TaskKind::Bash,
            Self::Script(Shell::Batch, _) => TaskKind::Batch,
            Self::Script(Shell::Powershell, _) => TaskKind::Powershell,
            Self::Editor(_) => TaskKind::Editor,
        }
    }

    /// What whoever runs it fills in.
    pub fn parameters(&self) -> &[task::Parameter] {
        match self {
            Self::Script(..) => &[],
            Self::Editor(document) => &document.parameters,
        }
    }
}

/// Validated input for a task, all of which a version keeps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskInput {
    pub name: String,
    pub description: String,
    /// At least one, in order.
    pub systems: Vec<System>,
    /// In seconds.
    pub timeout: u32,
    pub content: TaskContent,
}

/// A name for a task or a scheduled one.
pub fn task_name(name: &str) -> Result<String, ValidationError> {
    let name = name.trim();
    let chars = name.chars().count();
    if chars == 0 || chars > MAX_TASK_NAME_CHARS || name.chars().any(char::is_control) {
        return Err(ValidationError::new(
            "name",
            format!("must be 1 to {MAX_TASK_NAME_CHARS} characters"),
        ));
    }
    Ok(name.to_owned())
}

impl TaskInput {
    /// Checks everything but a document's rows, whose problems have places
    /// of their own: see [`Document::problems`].
    pub fn new(
        name: &str,
        description: &str,
        systems: &[System],
        timeout: u32,
        content: TaskContent,
    ) -> Result<Self, ValidationError> {
        let description = description.trim();
        if description.chars().count() > MAX_TASK_DESCRIPTION_CHARS || description.contains('\0') {
            return Err(ValidationError::new(
                "description",
                format!("must be at most {MAX_TASK_DESCRIPTION_CHARS} characters"),
            ));
        }
        if timeout == 0 || timeout > MAX_TIMEOUT {
            return Err(ValidationError::new(
                "timeout",
                "must be 1 second to 24 hours",
            ));
        }
        let systems: Vec<System> = systems
            .iter()
            .copied()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if systems.is_empty() {
            return Err(ValidationError::new("systems", "must name at least one"));
        }
        if let TaskContent::Script(shell, script) = &content {
            if script.trim().is_empty() {
                return Err(ValidationError::new("script", "must not be empty"));
            }
            if script.len() > MAX_SCRIPT_BYTES {
                return Err(ValidationError::new("script", "must be at most 1 MB"));
            }
            if script.contains('\0') {
                return Err(ValidationError::new("script", "must be text"));
            }
            if !systems.iter().all(|s| shell.runs_on(*s)) {
                return Err(ValidationError::new(
                    "systems",
                    "has one that does not run this kind of script",
                ));
            }
        }
        Ok(Self {
            name: task_name(name)?,
            description: description.to_owned(),
            systems,
            timeout,
            content,
        })
    }
}

/// A task as it was saved at some time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskVersion {
    pub id: TaskVersionId,
    pub task_id: TaskId,
    pub task_short_id: i64,
    pub number: i32,
    pub input: TaskInput,
    /// The person's name.
    pub saved_by: Option<String>,
    pub saved_at: OffsetDateTime,
    pub restored_from: Option<i32>,
}

/// The devices a job is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Devices(Vec<DeviceId>),
    Site(SiteId),
    Company(CompanyId),
    /// Whoever is in it when the job is made.
    Group(DeviceGroupId),
    All,
}

impl Target {
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Devices(_) => "devices",
            Self::Site(_) => "site",
            Self::Company(_) => "company",
            Self::Group(_) => "group",
            Self::All => "all",
        }
    }
}

/// How many runs of a job have which status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RunCounts {
    pub queued: i64,
    pub sent: i64,
    pub running: i64,
    pub succeeded: i64,
    pub failed: i64,
    pub timed_out: i64,
    pub cancelled: i64,
    pub expired: i64,
    pub skipped: i64,
}

/// Which run it is, for whoever is told about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RunRef {
    pub run: RunId,
    pub job: JobId,
    pub device: DeviceId,
    pub company: CompanyId,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn input(systems: &[System], timeout: u32, content: TaskContent) -> Result<TaskInput, String> {
        TaskInput::new(" Tidy ", "", systems, timeout, content).map_err(|e| e.to_string())
    }

    #[test]
    fn a_task_is_checked() {
        use System::{Linux, Macos, Windows};
        let bash = |s: &str| TaskContent::Script(Shell::Bash, s.into());
        let ok = input(&[Linux, Macos, Linux], 600, bash("true")).unwrap();
        assert_eq!(
            (ok.name.as_str(), &*ok.systems),
            ("Tidy", &[Macos, Linux][..])
        );
        assert_eq!(ok.content.kind(), TaskKind::Bash);
        for (systems, timeout, content, why) in [
            (&[][..], 600, bash("true"), "systems"),
            (&[Windows, Linux], 600, bash("true"), "systems"),
            (&[Linux], 0, bash("true"), "timeout"),
            (&[Linux], MAX_TIMEOUT + 1, bash("true"), "timeout"),
            (&[Linux], 600, bash(" \n"), "script"),
            (&[Linux], 600, bash("a\0"), "script"),
            (
                &[Linux],
                600,
                bash(&"a".repeat(MAX_SCRIPT_BYTES + 1)),
                "script",
            ),
            (
                &[Linux],
                600,
                TaskContent::Script(Shell::Batch, "dir".into()),
                "systems",
            ),
        ] {
            let e = input(systems, timeout, content).unwrap_err();
            assert!(e.contains(why), "{e}");
        }
        assert!(TaskInput::new("", "", &[Linux], 1, bash("true")).is_err());
    }
}
