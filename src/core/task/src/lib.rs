// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A task built in the Script Editor: its form, what makes it acceptable, and
//! the interpreter that runs it.
//!
//! The server stores a [`Document`] and refuses one that would not run
//! ([`Document::problems`]). It travels to the device as it is, where the
//! agent runs it with [`Interpreter`]; so do the simulated agents, with a
//! [`Host`] of their own.

mod check;
mod document;
mod output;
mod run;
mod variables;

pub use check::{Place, Problem};
pub use document::{
    Comparison, Condition, DefaultSource, DefaultValue, Document, FORMAT, Join, OnFailure,
    Parameter, ParameterKind, Repeat, Row, RunStep, Shell, Step, System, Test,
};
pub use output::{Directives, Mask};
pub use run::{Ended, Exit, Host, Interpreter, Outcome, RowReport, RowResult, Script};
pub use variables::{BUILT_IN, MAX_VALUE_BYTES, Variables, environment_name, is_name, shorten};

/// Logic rows nest at most this deep.
pub const MAX_DEPTH: usize = 8;
/// A loop's rounds.
pub const MAX_ROUNDS: u32 = 1000;
/// Rows of one task, those inside logic rows included.
pub const MAX_ROWS: usize = 500;
pub const MAX_PARAMETERS: usize = 50;
pub const MAX_RETRIES: u32 = 5;
/// A script, whether a task of its own or a row's.
pub const MAX_SCRIPT_BYTES: usize = 1 << 20;
/// The longest a task may take, in seconds: a day.
pub const MAX_TIMEOUT: u32 = 24 * 60 * 60;
