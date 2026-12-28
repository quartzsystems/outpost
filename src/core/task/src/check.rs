// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

use std::{collections::HashSet, fmt};

use crate::{
    BUILT_IN, Condition, Document, FORMAT, MAX_DEPTH, MAX_PARAMETERS, MAX_RETRIES, MAX_ROUNDS,
    MAX_ROWS, MAX_SCRIPT_BYTES, MAX_TIMEOUT, MAX_VALUE_BYTES, OnFailure, Parameter, ParameterKind,
    Repeat, Row, Step, is_name, output::names_set, variables::references,
};

const MAX_LABEL_CHARS: usize = 100;
const MAX_ID_BYTES: usize = 64;

/// Where in a task something is wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    Task,
    /// By its index.
    Parameter(usize),
    /// By its id.
    Row(String),
}

/// Why a task would not run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub place: Place,
    pub message: String,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl Parameter {
    /// The value as rows get it. An error is what is wrong with it.
    pub fn accept(&self, value: &str) -> Result<String, String> {
        if value.len() > MAX_VALUE_BYTES {
            return Err(format!("must be at most {MAX_VALUE_BYTES} bytes"));
        }
        match self.kind {
            ParameterKind::Text => Ok(value.to_owned()),
            ParameterKind::Number => {
                let value = value.trim();
                let number = value.parse::<f64>().is_ok_and(f64::is_finite);
                if number || value.is_empty() {
                    Ok(value.to_owned())
                } else {
                    Err("must be a number".into())
                }
            }
            ParameterKind::YesNo => match value.trim() {
                v @ ("yes" | "no" | "") => Ok(v.to_owned()),
                _ => Err("must be yes or no".into()),
            },
        }
    }

    /// The value for a run that was given this one, or none.
    pub fn fill(&self, given: Option<&str>) -> Result<String, String> {
        let default = self.default.as_ref().map(|d| d.value.as_str());
        let value = self.accept(given.or(default).unwrap_or_default())?;
        if self.required && value.trim().is_empty() {
            return Err("is required".into());
        }
        Ok(value)
    }
}

struct Checking<'a> {
    known: HashSet<String>,
    problems: Vec<Problem>,
    ids: HashSet<&'a str>,
}

impl Checking<'_> {
    fn add(&mut self, place: Place, message: impl Into<String>) {
        self.problems.push(Problem {
            place,
            message: message.into(),
        });
    }

    fn row(&mut self, row: &Row, message: impl Into<String>) {
        self.add(Place::Row(row.id.clone()), message);
    }

    fn known(&mut self, row: &Row, name: &str) {
        if !self.known.contains(&name.to_ascii_lowercase()) {
            self.row(row, format!("there is no variable '{name}'"));
        }
    }

    fn value(&mut self, row: &Row, text: &str) {
        if text.len() > MAX_VALUE_BYTES {
            self.row(
                row,
                format!("a value must be at most {MAX_VALUE_BYTES} bytes"),
            );
        }
        for name in references(text) {
            self.known(row, name);
        }
    }

    fn settable(&mut self, row: &Row, name: &str) {
        if !is_name(name) {
            self.row(
                row,
                "a variable's name is letters, digits and underscores, and does not begin with a digit",
            );
        } else if BUILT_IN.contains(&name.to_ascii_lowercase().as_str()) {
            self.row(row, format!("'{name}' is built in and cannot be set"));
        }
    }

    fn condition(&mut self, row: &Row, condition: &Condition) {
        if condition.tests.is_empty() || condition.tests.len() > 50 {
            self.row(row, "needs 1 to 50 conditions");
        }
        for test in &condition.tests {
            self.known(row, &test.variable);
            if test.comparison.needs_value() {
                self.value(row, &test.value);
            }
        }
    }
}

impl Document {
    /// Everything for which this would not run; empty if it would.
    pub fn problems(&self) -> Vec<Problem> {
        let mut c = Checking {
            known: BUILT_IN.iter().map(|&n| n.to_owned()).collect(),
            problems: Vec::new(),
            ids: HashSet::new(),
        };
        if self.format != FORMAT {
            c.add(
                Place::Task,
                format!("the format {} is not known", self.format),
            );
            return c.problems;
        }
        self.check_parameters(&mut c);
        // A loop may use what a later row sets, so all of them count.
        let mut rows = 0;
        self.each(&mut |row, _| {
            rows += 1;
            match &row.step {
                Step::SetVariable { variable, .. } => {
                    c.known.insert(variable.to_ascii_lowercase());
                }
                Step::Run(run) => {
                    c.known
                        .extend(run.save_output_to.iter().map(|n| n.to_ascii_lowercase()));
                    c.known
                        .extend(names_set(&run.script).map(str::to_ascii_lowercase));
                }
                _ => {}
            }
        });
        if rows == 0 {
            c.add(Place::Task, "needs at least one row");
        }
        if rows > MAX_ROWS {
            c.add(Place::Task, format!("must have at most {MAX_ROWS} rows"));
        }
        self.each(&mut |row, depth| c.check_row(row, depth));
        c.problems
    }

    fn check_parameters(&self, c: &mut Checking<'_>) {
        if self.parameters.len() > MAX_PARAMETERS {
            c.add(
                Place::Task,
                format!("must have at most {MAX_PARAMETERS} parameters"),
            );
        }
        for (i, p) in self.parameters.iter().enumerate() {
            let place = || Place::Parameter(i);
            if !is_name(&p.name) {
                c.add(
                    place(),
                    "a name is letters, digits and underscores, and does not begin with a digit",
                );
            } else if !c.known.insert(p.name.to_ascii_lowercase()) {
                c.add(place(), format!("'{}' is there already", p.name));
            }
            if p.label.chars().count() > MAX_LABEL_CHARS || p.label.chars().any(char::is_control) {
                c.add(
                    place(),
                    format!("a label must be at most {MAX_LABEL_CHARS} characters"),
                );
            }
            if let Some(default) = &p.default {
                if p.secret {
                    c.add(place(), "a secret has no default");
                } else if let Err(e) = p.accept(&default.value) {
                    c.add(place(), format!("the default {e}"));
                }
            }
        }
    }
}

impl<'a> Checking<'a> {
    fn check_row(&mut self, row: &'a Row, depth: usize) {
        if row.id.is_empty() || row.id.len() > MAX_ID_BYTES || !self.ids.insert(&row.id) {
            self.row(row, "needs an id of its own");
        }
        if row.name.chars().count() > MAX_LABEL_CHARS || row.name.chars().any(char::is_control) {
            self.row(
                row,
                format!("a name must be at most {MAX_LABEL_CHARS} characters"),
            );
        }
        let is_logic = matches!(row.step, Step::If { .. } | Step::Loop { .. });
        if is_logic && depth >= MAX_DEPTH {
            self.row(row, format!("logic rows nest at most {MAX_DEPTH} deep"));
        }
        if is_logic && row.on_failure == OnFailure::Continue {
            self.row(row, "only an action can continue when it fails");
        }
        match &row.step {
            Step::Run(run) => {
                if run.script.trim().is_empty() {
                    self.row(row, "needs a script");
                }
                if run.script.len() > MAX_SCRIPT_BYTES {
                    self.row(row, "a script must be at most 1 MB");
                }
                if run.timeout.is_some_and(|t| t == 0 || t > MAX_TIMEOUT) {
                    self.row(row, "a timeout must be 1 second to 24 hours");
                }
                if run.retries > MAX_RETRIES {
                    self.row(row, format!("must have at most {MAX_RETRIES} retries"));
                }
                if let Some(name) = &run.save_output_to {
                    self.settable(row, name);
                }
            }
            Step::SetVariable { variable, value } => {
                self.settable(row, variable);
                self.value(row, value);
            }
            Step::Log { text } => self.value(row, text),
            Step::Wait { seconds } => {
                if *seconds == 0 || *seconds > MAX_TIMEOUT {
                    self.row(row, "must wait 1 second to 24 hours");
                }
            }
            Step::EndTask { message, .. } => self.value(row, message),
            Step::If {
                condition,
                then,
                otherwise,
            } => {
                self.condition(row, condition);
                if then.is_empty() {
                    self.row(row, "has no rows to run when the condition holds");
                }
                if otherwise.as_ref().is_some_and(Vec::is_empty) {
                    self.row(row, "has no rows to run when the condition does not hold");
                }
            }
            Step::Loop { repeat, rows } => {
                match repeat {
                    Repeat::Times { times } => {
                        if *times == 0 || *times > MAX_ROUNDS {
                            self.row(row, format!("must repeat 1 to {MAX_ROUNDS} times"));
                        }
                    }
                    Repeat::While { condition } => self.condition(row, condition),
                }
                if rows.is_empty() {
                    self.row(row, "has no rows to repeat");
                }
            }
        }
    }
}
