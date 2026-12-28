// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

use serde::{Deserialize, Serialize};
#[cfg(feature = "openapi")]
use utoipa::ToSchema;

/// The form a [`Document`] has now.
pub const FORMAT: u32 = 1;

/// A Script Editor task: parameters, and rows that run from top to bottom.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema), schema(as = TaskDocument))]
#[serde(deny_unknown_fields)]
pub struct Document {
    /// Of this document's form; 1.
    pub format: u32,
    pub parameters: Vec<Parameter>,
    pub rows: Vec<Row>,
}

/// Something whoever runs the task fills in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema), schema(as = TaskParameter))]
#[serde(deny_unknown_fields)]
pub struct Parameter {
    /// Letters, digits and underscores. Rows refer to it by this name.
    pub name: String,
    /// What whoever runs the task sees; the name if empty.
    pub label: String,
    pub kind: ParameterKind,
    #[cfg_attr(feature = "openapi", schema(required = true))]
    pub default: Option<DefaultValue>,
    pub required: bool,
    /// Its value is never shown or stored readably. It has no default.
    pub secret: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema), schema(as = TaskParameterKind))]
#[serde(rename_all = "snake_case")]
pub enum ParameterKind {
    Text,
    Number,
    /// `yes` or `no`.
    YesNo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema), schema(as = TaskParameterDefault))]
#[serde(deny_unknown_fields)]
pub struct DefaultValue {
    pub source: DefaultSource,
    pub value: String,
}

/// Where a default comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema), schema(as = TaskParameterDefaultSource))]
#[serde(rename_all = "snake_case")]
pub enum DefaultSource {
    /// Typed in on the task.
    Typed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema), schema(as = TaskRow))]
#[serde(deny_unknown_fields)]
pub struct Row {
    /// Unique in the task, and the same from version to version.
    pub id: String,
    /// Shown in place of the default wording; may be empty.
    pub name: String,
    /// One that is not is skipped, with everything in it.
    pub enabled: bool,
    pub on_failure: OnFailure,
    pub step: Step,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema), schema(as = TaskRowOnFailure))]
#[serde(rename_all = "snake_case")]
pub enum OnFailure {
    /// The task fails.
    Fail,
    Continue,
}

/// What a row does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema), schema(as = TaskStep))]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Step {
    /// Runs a script. Skipped on a system that does not have the shell.
    Run(RunStep),
    /// Sets a variable to a value.
    SetVariable {
        variable: String,
        value: String,
    },
    /// Writes a line to the output.
    Log {
        text: String,
    },
    Wait {
        seconds: u32,
    },
    /// Ends the run, with a message.
    EndTask {
        succeeded: bool,
        message: String,
    },
    /// Runs one group of rows when the condition holds, and the other, if
    /// there is one, when not.
    If {
        condition: Condition,
        #[cfg_attr(feature = "openapi", schema(no_recursion))]
        then: Vec<Row>,
        #[cfg_attr(feature = "openapi", schema(no_recursion, required = true))]
        otherwise: Option<Vec<Row>>,
    },
    /// Repeats its rows.
    Loop {
        repeat: Repeat,
        #[cfg_attr(feature = "openapi", schema(no_recursion))]
        rows: Vec<Row>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema), schema(as = TaskRunStep))]
pub struct RunStep {
    pub shell: Shell,
    pub script: String,
    /// In seconds; null: only the task's own counts.
    #[cfg_attr(feature = "openapi", schema(required = true))]
    pub timeout: Option<u32>,
    /// Tried this many times more if it fails.
    pub retries: u32,
    /// The variable that gets what the script printed.
    #[cfg_attr(feature = "openapi", schema(required = true))]
    pub save_output_to: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema), schema(as = TaskShell))]
#[serde(rename_all = "snake_case")]
pub enum Shell {
    Bash,
    Batch,
    Powershell,
}

/// An operating system a task is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema), schema(as = TaskSystem))]
#[serde(rename_all = "snake_case")]
pub enum System {
    Windows,
    Macos,
    Linux,
}

impl Shell {
    pub const fn runs_on(self, system: System) -> bool {
        match self {
            Self::Bash => !matches!(system, System::Windows),
            Self::Batch | Self::Powershell => matches!(system, System::Windows),
        }
    }
}

impl System {
    pub const ALL: [Self; 3] = [Self::Windows, Self::Macos, Self::Linux];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Macos => "macos",
            Self::Linux => "linux",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema), schema(as = TaskRepeat))]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Repeat {
    Times { times: u32 },
    While { condition: Condition },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema), schema(as = TaskCondition))]
#[serde(deny_unknown_fields)]
pub struct Condition {
    pub join: Join,
    pub tests: Vec<Test>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema), schema(as = TaskConditionJoin))]
#[serde(rename_all = "snake_case")]
pub enum Join {
    All,
    Any,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema), schema(as = TaskTest))]
#[serde(deny_unknown_fields)]
pub struct Test {
    /// Its name, without `@`.
    pub variable: String,
    pub comparison: Comparison,
    /// Of no meaning for the comparisons with nothing.
    pub value: String,
}

/// Equal are equal texts and equal numbers. Greater and less are for numbers:
/// they do not hold if either is none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema), schema(as = TaskComparison))]
#[serde(rename_all = "snake_case")]
pub enum Comparison {
    Equals,
    NotEquals,
    Contains,
    NotContains,
    Greater,
    Less,
    Empty,
    NotEmpty,
}

impl Comparison {
    pub const fn needs_value(self) -> bool {
        !matches!(self, Self::Empty | Self::NotEmpty)
    }

    pub fn holds(self, left: &str, right: &str) -> bool {
        let number = |s: &str| s.trim().parse::<f64>().ok().filter(|n| n.is_finite());
        let numbers = number(left).zip(number(right));
        let equal = || left == right || numbers.is_some_and(|(l, r)| l == r);
        match self {
            Self::Equals => equal(),
            Self::NotEquals => !equal(),
            Self::Contains => left.contains(right),
            Self::NotContains => !left.contains(right),
            Self::Greater => numbers.is_some_and(|(l, r)| l > r),
            Self::Less => numbers.is_some_and(|(l, r)| l < r),
            Self::Empty => left.trim().is_empty(),
            Self::NotEmpty => !left.trim().is_empty(),
        }
    }
}

impl Row {
    /// The groups of rows inside this one.
    pub fn groups(&self) -> impl Iterator<Item = &[Row]> {
        let (first, second) = match &self.step {
            Step::If {
                then, otherwise, ..
            } => (Some(then), otherwise.as_ref()),
            Step::Loop { rows, .. } => (Some(rows), None),
            _ => (None, None),
        };
        first.into_iter().chain(second).map(Vec::as_slice)
    }
}

impl Document {
    /// Calls `f` with every row, in the order they are shown, and how many
    /// logic rows it is in.
    pub fn each<'a>(&'a self, f: &mut impl FnMut(&'a Row, usize)) {
        fn go<'a>(rows: &'a [Row], depth: usize, f: &mut impl FnMut(&'a Row, usize)) {
            for row in rows {
                f(row, depth);
                for group in row.groups() {
                    go(group, depth + 1, f);
                }
            }
        }
        go(&self.rows, 0, f);
    }
}
