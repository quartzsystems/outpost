// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

use std::{future::Future, pin::Pin};

use crate::{
    BUILT_IN, Condition, Document, Join, MAX_ROUNDS, OnFailure, Repeat, Row, RunStep, Shell, Step,
    System, Variables,
};

/// A script for the [`Host`] to run.
#[derive(Debug)]
pub struct Script<'a> {
    /// The row it is in.
    pub row: &'a str,
    pub shell: Shell,
    pub text: &'a str,
    pub environment: Vec<(String, String)>,
    /// In seconds; `None` for no limit but the task's.
    pub timeout: Option<u32>,
}

/// How a script came to its end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Exit {
    Code(i32),
    TimedOut,
    /// It could not be started, and why.
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ended {
    pub exit: Exit,
    /// What it printed, or the start of that, without the lines that set
    /// something.
    pub output: String,
    /// What those lines set.
    pub set: Vec<(String, String)>,
}

/// What the interpreter needs done. Whoever runs it stops it by dropping it:
/// nothing here has to be asked first.
pub trait Host: Send {
    /// Runs a script to its end, with every process it started.
    fn run(&mut self, script: Script<'_>) -> impl Future<Output = Ended> + Send;
    /// Writes a line to the run's output, for a row.
    fn log(&mut self, row: &str, line: &str) -> impl Future<Output = ()> + Send;
    fn wait(&mut self, seconds: u32) -> impl Future<Output = ()> + Send;
    /// Lets others go on: a loop may otherwise never pause.
    fn breathe(&mut self) -> impl Future<Output = ()> + Send;
    /// The time, as rows see it.
    fn now(&self) -> String;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowResult {
    Succeeded,
    Failed,
    Skipped,
}

/// What became of a row, the last time it was its turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowReport {
    pub row: String,
    pub result: RowResult,
    /// How often its script was tried, that time.
    pub tries: u32,
    /// How often it was its turn.
    pub rounds: u32,
    /// Of its script, if it has one that ran.
    pub exit_code: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// With the message of an End Task row, or an empty one.
    Succeeded(String),
    Failed {
        reason: String,
        exit_code: Option<i32>,
    },
}

/// Runs a [`Document`].
pub struct Interpreter {
    system: System,
    variables: Variables,
    /// Every row that had its turn, in the order they first had it.
    pub rows: Vec<RowReport>,
}

/// `Err` ends the run.
type Went = Result<(), Outcome>;
type Going<'f> = Pin<Box<dyn Future<Output = Went> + Send + 'f>>;

impl Interpreter {
    /// `variables` are the parameters, and those built in that do not change
    /// while it runs.
    pub fn new(system: System, variables: Variables) -> Self {
        Self {
            system,
            variables,
            rows: Vec::new(),
        }
    }

    pub async fn run<H: Host>(&mut self, document: &Document, host: &mut H) -> Outcome {
        match self.go(&document.rows, host).await {
            Ok(()) => Outcome::Succeeded(String::new()),
            Err(outcome) => outcome,
        }
    }

    fn go<'f, H: Host>(&'f mut self, rows: &'f [Row], host: &'f mut H) -> Going<'f> {
        Box::pin(async move {
            for row in rows {
                if !row.enabled {
                    self.report(row, RowResult::Skipped, 0, None);
                    continue;
                }
                self.variables.set("now", &host.now());
                self.step(row, host).await?;
            }
            Ok(())
        })
    }

    async fn step<H: Host>(&mut self, row: &Row, host: &mut H) -> Went {
        match &row.step {
            Step::Run(run) => return self.script(row, run, host).await,
            Step::SetVariable { variable, value } => {
                let value = self.variables.expand(value);
                self.variables.set(variable, &value);
            }
            Step::Log { text } => host.log(&row.id, &self.variables.expand(text)).await,
            Step::Wait { seconds } => host.wait(*seconds).await,
            Step::EndTask { succeeded, message } => {
                let message = self.variables.expand(message);
                self.report(row, RowResult::Succeeded, 0, None);
                if !message.is_empty() {
                    host.log(&row.id, &message).await;
                }
                return Err(if *succeeded {
                    Outcome::Succeeded(message)
                } else {
                    Outcome::Failed {
                        reason: message,
                        exit_code: None,
                    }
                });
            }
            Step::If {
                condition,
                then,
                otherwise,
            } => {
                let rows = if self.holds(condition) {
                    Some(then)
                } else {
                    otherwise.as_ref()
                };
                self.report(row, RowResult::Succeeded, 0, None);
                if let Some(rows) = rows {
                    self.go(rows, host).await?;
                }
                return Ok(());
            }
            Step::Loop { repeat, rows } => return self.repeat(row, repeat, rows, host).await,
        }
        self.report(row, RowResult::Succeeded, 0, None);
        Ok(())
    }

    async fn repeat<H: Host>(
        &mut self,
        row: &Row,
        repeat: &Repeat,
        rows: &[Row],
        host: &mut H,
    ) -> Went {
        self.report(row, RowResult::Succeeded, 0, None);
        let mut round = 0;
        loop {
            let again = match repeat {
                Repeat::Times { times } => round < *times,
                Repeat::While { condition } => {
                    self.variables.set("now", &host.now());
                    self.holds(condition)
                }
            };
            if !again {
                return Ok(());
            }
            if round == MAX_ROUNDS {
                self.amend(row, RowResult::Failed);
                let reason = format!("a loop did not end within {MAX_ROUNDS} rounds");
                host.log(&row.id, &reason).await;
                return Err(Outcome::Failed {
                    reason,
                    exit_code: None,
                });
            }
            round += 1;
            host.breathe().await;
            self.go(rows, host).await?;
        }
    }

    async fn script<H: Host>(&mut self, row: &Row, run: &RunStep, host: &mut H) -> Went {
        if !run.shell.runs_on(self.system) {
            self.report(row, RowResult::Skipped, 0, None);
            return Ok(());
        }
        let mut tries = 0;
        let ended = loop {
            tries += 1;
            let ended = host
                .run(Script {
                    row: &row.id,
                    shell: run.shell,
                    text: &run.script,
                    environment: self.variables.environment(),
                    timeout: run.timeout,
                })
                .await;
            if ended.exit == Exit::Code(0) || tries > run.retries {
                break ended;
            }
        };
        let code = match ended.exit {
            Exit::Code(code) => Some(code),
            _ => None,
        };
        // -1, so that a condition sees that it went wrong.
        self.variables
            .set("exit_code", &code.unwrap_or(-1).to_string());
        let output = ended.output.trim_end_matches(['\r', '\n']);
        self.variables.set("output", output);
        if let Some(name) = &run.save_output_to {
            self.variables.set(name, output);
        }
        for (name, value) in &ended.set {
            if BUILT_IN.contains(&name.to_ascii_lowercase().as_str()) {
                let line = format!("'{name}' is built in and was not set");
                host.log(&row.id, &line).await;
            } else {
                self.variables.set(name, value);
            }
        }
        if code == Some(0) {
            self.report(row, RowResult::Succeeded, tries, code);
            return Ok(());
        }
        self.report(row, RowResult::Failed, tries, code);
        let reason = match ended.exit {
            Exit::Code(code) => format!("a script ended with exit code {code}"),
            Exit::TimedOut => "a script reached its row's timeout".to_owned(),
            Exit::Failed(why) => format!("a script could not run: {why}"),
        };
        if code.is_none() {
            host.log(&row.id, &reason).await;
        }
        match row.on_failure {
            OnFailure::Continue => Ok(()),
            OnFailure::Fail => Err(Outcome::Failed {
                reason,
                exit_code: code,
            }),
        }
    }

    fn holds(&self, condition: &Condition) -> bool {
        let mut tests = condition.tests.iter().map(|t| {
            let value = self.variables.expand(&t.value);
            t.comparison.holds(self.variables.get(&t.variable), &value)
        });
        match condition.join {
            Join::All => tests.all(|t| t),
            Join::Any => tests.any(|t| t),
        }
    }

    fn report(&mut self, row: &Row, result: RowResult, tries: u32, exit_code: Option<i32>) {
        let rounds = 1;
        match self.rows.iter_mut().find(|r| r.row == row.id) {
            Some(r) => {
                *r = RowReport {
                    row: std::mem::take(&mut r.row),
                    result,
                    tries,
                    rounds: r.rounds + 1,
                    exit_code,
                }
            }
            None => self.rows.push(RowReport {
                row: row.id.clone(),
                result,
                tries,
                rounds,
                exit_code,
            }),
        }
    }

    fn amend(&mut self, row: &Row, result: RowResult) {
        if let Some(r) = self.rows.iter_mut().find(|r| r.row == row.id) {
            r.result = result;
        }
    }
}
