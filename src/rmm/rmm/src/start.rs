// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Making a job: what a person and a schedule have in common.

use std::collections::BTreeMap;

use http::{ApiError, ApiResult, PlacedProblem};
use model::{
    CompanyId, DeviceGroupId, DeviceId, JobId, OffsetDateTime, RunStatus, ScheduledTaskId, SiteId,
    Target, TaskVersion, UserId, system_of,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use task::Parameter;
use utoipa::ToSchema;
use uuid::Uuid;

use http::commands::CommandKeys;

use crate::Rmm;

/// How long a run waits for its device unless told otherwise, in seconds.
pub const DEFAULT_WAIT: u32 = 24 * 60 * 60;
/// 1 minute to 30 days.
const WAITS: std::ops::RangeInclusive<u32> = 60..=30 * 24 * 60 * 60;
/// How long a connected device has to take a run that waits for none.
pub(crate) const AT_ONCE: time::Duration = time::Duration::seconds(60);
pub(crate) const MAX_DEVICES: usize = 10_000;

/// The devices a task is to run on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TaskTarget {
    Devices {
        device_ids: Vec<Uuid>,
    },
    Site {
        site_id: Uuid,
    },
    Company {
        company_id: Uuid,
    },
    /// Whoever is in it when the task starts. A group for all companies needs
    /// access to all of them.
    Group {
        group_id: Uuid,
    },
    /// Needs access to all companies.
    All,
}

impl TaskTarget {
    pub fn validate(self) -> ApiResult<Target> {
        Ok(match self {
            Self::Devices { mut device_ids } => {
                device_ids.sort_unstable();
                device_ids.dedup();
                if device_ids.is_empty() || device_ids.len() > MAX_DEVICES {
                    return Err(ApiError::validation(format!(
                        "device_ids: must be 1 to {MAX_DEVICES}"
                    )));
                }
                Target::Devices(device_ids.into_iter().map(DeviceId::from_uuid).collect())
            }
            Self::Site { site_id } => Target::Site(SiteId::from_uuid(site_id)),
            Self::Company { company_id } => Target::Company(CompanyId::from_uuid(company_id)),
            Self::Group { group_id } => Target::Group(DeviceGroupId::from_uuid(group_id)),
            Self::All => Target::All,
        })
    }
}

impl From<Target> for TaskTarget {
    fn from(t: Target) -> Self {
        match t {
            Target::Devices(ids) => Self::Devices {
                device_ids: ids.iter().map(DeviceId::as_uuid).collect(),
            },
            Target::Site(id) => Self::Site {
                site_id: id.as_uuid(),
            },
            Target::Company(id) => Self::Company {
                company_id: id.as_uuid(),
            },
            Target::Group(id) => Self::Group {
                group_id: id.as_uuid(),
            },
            Target::All => Self::All,
        }
    }
}

/// A parameter's value, from whoever runs the task.
#[derive(Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ParameterInput {
    pub name: String,
    pub value: String,
}

/// Values may be secret: only the name is shown.
impl std::fmt::Debug for ParameterInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ParameterInput")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// A parameter as it was filled in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ParameterView {
    pub name: String,
    /// What people see instead of the name; may be empty.
    #[serde(default)]
    pub label: String,
    /// Null for a secret.
    #[schema(required = true)]
    pub value: Option<String>,
    pub secret: bool,
}

/// Seconds a run waits for its device; `None` for not at all.
pub fn validate_wait(wait: Option<u32>) -> ApiResult<Option<u32>> {
    if wait.is_some_and(|w| !WAITS.contains(&w)) {
        return Err(ApiError::validation(
            "wait_seconds: must be 1 minute to 30 days",
        ));
    }
    Ok(wait)
}

/// Values for a task's parameters, the secret ones apart.
#[derive(Default)]
pub struct Filled {
    pub shown: Vec<ParameterView>,
    pub secrets: BTreeMap<String, String>,
}

impl Filled {
    /// Checks what was given against what the task wants. `kept` has secrets
    /// given before, for one that is missing now.
    pub fn new(
        wanted: &[Parameter],
        given: &[ParameterInput],
        kept: &BTreeMap<String, String>,
    ) -> ApiResult<Self> {
        let mut problems = Vec::new();
        for g in given {
            if !wanted.iter().any(|p| p.name.eq_ignore_ascii_case(&g.name)) {
                return Err(ApiError::validation("The task has no such parameter."));
            }
        }
        let mut filled = Self::default();
        for (i, p) in wanted.iter().enumerate() {
            let value = given
                .iter()
                .find(|g| g.name.eq_ignore_ascii_case(&p.name))
                .map(|g| g.value.as_str())
                .or_else(|| kept.get(&p.name).filter(|_| p.secret).map(String::as_str));
            match p.fill(value) {
                Ok(value) if value.contains('\0') => {
                    problems.push((i, format!("{} must be text", name_of(p))));
                }
                Ok(value) => {
                    filled.shown.push(ParameterView {
                        name: p.name.clone(),
                        label: p.label.clone(),
                        value: (!p.secret).then(|| value.clone()),
                        secret: p.secret,
                    });
                    if p.secret {
                        filled.secrets.insert(p.name.clone(), value);
                    }
                }
                Err(e) => problems.push((i, format!("{} {e}", name_of(p)))),
            }
        }
        if problems.is_empty() {
            return Ok(filled);
        }
        let detail = problems
            .iter()
            .map(|(_, d)| d.as_str())
            .collect::<Vec<_>>()
            .join("; ");
        Err(ApiError::validation(detail).with_problems(
            problems
                .into_iter()
                .map(|(i, detail)| PlacedProblem {
                    row: None,
                    parameter: u32::try_from(i).ok(),
                    detail,
                })
                .collect(),
        ))
    }

    /// The secrets, sealed for the job or scheduled task with this id.
    pub fn seal(&self, keys: &CommandKeys, id: Uuid) -> ApiResult<Option<Vec<u8>>> {
        if self.secrets.is_empty() {
            return Ok(None);
        }
        let plain = serde_json::to_vec(&self.secrets).map_err(ApiError::internal)?;
        keys.seal()
            .seal(&plain, id.as_bytes())
            .map(Some)
            .map_err(ApiError::internal)
    }
}

fn name_of(p: &Parameter) -> &str {
    if p.label.is_empty() {
        &p.name
    } else {
        &p.label
    }
}

/// Opens the secrets of the job or scheduled task with this id.
pub fn open_secrets(
    keys: &CommandKeys,
    id: Uuid,
    sealed: Option<&[u8]>,
) -> Result<BTreeMap<String, String>, String> {
    let Some(sealed) = sealed else {
        return Ok(BTreeMap::new());
    };
    let plain = keys
        .seal()
        .open(sealed, id.as_bytes())
        .map_err(|e| e.to_string())?;
    // Its error could quote the text.
    serde_json::from_slice(&plain).map_err(|_| "the stored secrets are damaged".to_owned())
}

/// The parameters as stored.
pub fn stored_parameters(value: Value) -> Vec<ParameterView> {
    serde_json::from_value(value).unwrap_or_default()
}

/// A job to make.
pub struct Start<'a> {
    pub version: &'a TaskVersion,
    pub filled: &'a Filled,
    pub target: &'a Target,
    /// Seconds a run waits for its device; `None` for not at all.
    pub wait: Option<u32>,
    pub by: Option<UserId>,
    pub scheduled: Option<ScheduledTaskId>,
}

/// How the devices of a target would fare.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, ToSchema)]
pub struct TargetSummary {
    /// Those it would run on.
    pub runs: usize,
    /// Of those, the ones that are offline now.
    pub offline: usize,
    /// Skipped: the task is not for their system.
    pub other_system: usize,
    /// Skipped: their policy has Scripts off.
    pub scripts_off: usize,
}

/// Whether a device runs this task; why not.
fn skipped(version: &TaskVersion, d: &db::jobs::Candidate) -> Option<String> {
    let system = system_of(d.family);
    if !version.input.systems.contains(&system) {
        let name = match system {
            task::System::Windows => "Windows",
            task::System::Macos => "macOS",
            task::System::Linux => "Linux",
        };
        return Some(format!("the task is not for {name}"));
    }
    (!d.scripts).then(|| format!("the policy {} has Scripts off", d.policy))
}

impl Rmm {
    fn is_online(&self, device: DeviceId) -> bool {
        self.agents.is_online(device, model::AgentKind::Rmm)
    }

    /// What a job for this target would do now.
    pub(crate) async fn summarize(
        &self,
        conn: &mut db::PgConnection,
        version: &TaskVersion,
        target: &Target,
    ) -> Result<TargetSummary, db::Error> {
        let mut summary = TargetSummary::default();
        for d in db::jobs::candidates(conn, target).await? {
            if !version.input.systems.contains(&system_of(d.family)) {
                summary.other_system += 1;
            } else if !d.scripts {
                summary.scripts_off += 1;
            } else {
                summary.runs += 1;
                summary.offline += usize::from(!self.is_online(d.device));
            }
        }
        Ok(summary)
    }

    /// Stores a job and its runs; its id and short id, or `None` if the
    /// target has no devices. Nothing is sent yet: that is for after the
    /// commit, with [`Rmm::deliver_job`].
    pub(crate) async fn start(
        &self,
        conn: &mut db::PgConnection,
        s: &Start<'_>,
    ) -> ApiResult<Option<(JobId, i64)>> {
        let devices = db::jobs::candidates(&mut *conn, s.target).await?;
        if devices.is_empty() {
            return Ok(None);
        }
        let runs: Vec<db::jobs::NewRun> = devices
            .iter()
            .map(|d| {
                let (status, reason) = if let Some(reason) = skipped(s.version, d) {
                    (RunStatus::Skipped, reason)
                } else if s.wait.is_none() && !self.is_online(d.device) {
                    (RunStatus::Expired, "the device was offline".to_owned())
                } else {
                    (RunStatus::Queued, String::new())
                };
                db::jobs::NewRun {
                    device: d.device,
                    company: d.company,
                    site: d.site,
                    status,
                    reason,
                }
            })
            .collect();
        let id = JobId::new();
        let wait = s
            .wait
            .map_or(AT_ONCE, |w| time::Duration::seconds(w.into()));
        let new = db::jobs::NewJob {
            id,
            what: db::jobs::What::Task {
                task: s.version.task_id,
                version: s.version.id,
            },
            started_by: s.by,
            scheduled: s.scheduled,
            parameters: json!(s.filled.shown),
            secrets: s.filled.seal(&self.command_keys, id.as_uuid())?,
            target: s.target,
            expires_at: OffsetDateTime::now_utc() + wait,
        };
        let short_id = db::jobs::create(conn, &new, &runs).await?;
        Ok(Some((id, short_id)))
    }
}

/// What the audit log says of a target.
pub fn audited_target(target: &Target) -> Value {
    match target {
        Target::Devices(ids) => json!({ "devices": ids }),
        Target::Site(id) => json!({ "site": id }),
        Target::Company(id) => json!({ "company": id }),
        Target::Group(id) => json!({ "group": id }),
        Target::All => json!("all devices"),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn secrets_are_kept_apart_and_sealed() {
        let wanted: Vec<Parameter> = serde_json::from_value(json!([
            { "name": "user", "label": "User", "kind": "text", "default": null,
              "required": true, "secret": false },
            { "name": "password", "label": "", "kind": "text", "default": null,
              "required": true, "secret": true },
        ]))
        .unwrap();
        let input = |name: &str, value: &str| ParameterInput {
            name: name.into(),
            value: value.into(),
        };
        let none = BTreeMap::new();
        let given = [input("user", "sam"), input("Password", "hunter2")];
        let filled = Filled::new(&wanted, &given, &none).unwrap();
        assert!(!json!(filled.shown).to_string().contains("hunter2"));
        assert!(!format!("{given:?}").contains("hunter2"));
        let keys = CommandKeys::throwaway().unwrap();
        let id = Uuid::now_v7();
        let sealed = filled.seal(&keys, id).unwrap().unwrap();
        let open = |id| open_secrets(&keys, id, Some(&sealed));
        assert_eq!(open(id).unwrap()["password"], "hunter2");
        assert!(open(Uuid::now_v7()).is_err());

        // What is missing is named; a secret that was given before is not.
        assert!(Filled::new(&wanted, &given[..1], &none).is_err());
        let again = Filled::new(&wanted, &given[..1], &filled.secrets).unwrap();
        assert_eq!(again.secrets, filled.secrets);
        let Err(e) = Filled::new(&wanted, &given[1..], &none) else {
            panic!("taken without a user");
        };
        assert_eq!(e.detail(), "User is required");
        assert!(Filled::new(&wanted, &[input("other", "x")], &none).is_err());
    }
}
