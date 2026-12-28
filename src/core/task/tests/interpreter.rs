// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Every kind of row and every comparison, with scripts that do what their
//! text says instead of running.

#![allow(clippy::unwrap_used, clippy::panic)]

use serde_json::{Value, json};
use task::{
    Document, Ended, Exit, Host, Interpreter, Outcome, Place, RowResult, Script, System, Variables,
};

/// Scripts are lines: `exit N`, `print X`, `::outpost set a=b`, `timeout`, `broken`.
#[derive(Default)]
struct Fake {
    log: Vec<String>,
    scripts: u32,
    waited: u32,
    /// The first this many scripts fail.
    failures: u32,
}

impl Host for Fake {
    async fn run(&mut self, script: Script<'_>) -> Ended {
        self.scripts += 1;
        let environment = |name: &str| {
            script
                .environment
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        let mut ended = Ended {
            exit: Exit::Code(0),
            output: String::new(),
            set: Vec::new(),
        };
        for line in script.text.lines() {
            match line.split_once(' ').unwrap_or((line, "")) {
                ("exit", code) => ended.exit = Exit::Code(code.parse().unwrap()),
                ("print", text) => {
                    ended.output += text;
                    ended.output += "\r\n";
                }
                ("env", name) => ended.output += &environment(name),
                ("::outpost", pair) => {
                    let (name, value) = pair["set ".len()..].split_once('=').unwrap();
                    ended.set.push((name.into(), value.into()));
                }
                ("timeout", _) => ended.exit = Exit::TimedOut,
                ("broken", _) => ended.exit = Exit::Failed("no shell".into()),
                other => panic!("{other:?}"),
            }
        }
        if self.scripts <= self.failures {
            ended.exit = Exit::Code(9);
        }
        ended
    }

    async fn log(&mut self, row: &str, line: &str) {
        self.log.push(format!("{row}: {line}"));
    }

    async fn wait(&mut self, seconds: u32) {
        self.waited += seconds;
    }

    async fn breathe(&mut self) {}

    fn now(&self) -> String {
        "2027-01-01T00:00:00Z".into()
    }
}

/// A future that never waits, run to its end.
fn ready<F: Future>(f: F) -> F::Output {
    let mut f = std::pin::pin!(f);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    match f.as_mut().poll(&mut cx) {
        std::task::Poll::Ready(out) => out,
        std::task::Poll::Pending => panic!("it waits"),
    }
}

fn document(rows: Value) -> Document {
    let parameters = json!([{ "name": "Limit", "label": "", "kind": "number",
        "default": { "source": "typed", "value": "10" }, "required": true, "secret": false }]);
    serde_json::from_value(json!({ "format": 1, "parameters": parameters, "rows": rows })).unwrap()
}

fn row(id: &str, step: Value) -> Value {
    json!({ "id": id, "name": "", "enabled": true, "on_failure": "fail", "step": step })
}

fn bash(id: &str, script: &str) -> Value {
    row(
        id,
        json!({ "kind": "run", "shell": "bash", "script": script,
        "timeout": null, "retries": 0, "save_output_to": null }),
    )
}

fn log(id: &str, text: &str) -> Value {
    row(id, json!({ "kind": "log", "text": text }))
}

fn when(variable: &str, comparison: &str, value: &str) -> Value {
    json!({ "join": "all",
        "tests": [{ "variable": variable, "comparison": comparison, "value": value }] })
}

fn run_with(rows: Value, host: &mut Fake) -> (Outcome, Interpreter) {
    let document = document(rows);
    assert_eq!(document.problems(), []);
    let mut variables = Variables::default();
    variables.set("limit", "10");
    variables.set("device_name", "ws-1");
    let mut interpreter = Interpreter::new(System::Linux, variables);
    let outcome = ready(interpreter.run(&document, host));
    (outcome, interpreter)
}

fn run(rows: Value) -> (Outcome, Vec<String>, Interpreter) {
    let mut host = Fake::default();
    let (outcome, interpreter) = run_with(rows, &mut host);
    (outcome, host.log, interpreter)
}

fn succeeded() -> Outcome {
    Outcome::Succeeded(String::new())
}

#[test]
fn scripts_get_variables_and_give_some_back() {
    let mut first = bash(
        "a",
        "print 7\n::outpost set Free_GB=7\n::outpost set device_name=x",
    );
    first["step"]["save_output_to"] = json!("said");
    let (outcome, said, interpreter) = run(json!([
        first,
        log(
            "b",
            "@free_gb@ @said@ @output@ @exit_code@ @device_name@ @limit@ @now@"
        ),
        bash("c", "env OUTPOST_FREE_GB\nenv OUTPOST_LIMIT"),
        log("d", "@output@"),
    ]));
    assert_eq!(outcome, succeeded());
    assert_eq!(
        said,
        [
            "a: 'device_name' is built in and was not set",
            "b: 7 7 7 0 ws-1 10 2027-01-01T00:00:00Z",
            "d: 710",
        ]
    );
    assert!(
        interpreter
            .rows
            .iter()
            .all(|r| r.result == RowResult::Succeeded)
    );
}

#[test]
fn a_failure_ends_the_run_unless_the_row_goes_on() {
    let (outcome, said, interpreter) = run(json!([bash("a", "exit 3"), log("b", "no")]));
    assert_eq!(
        outcome,
        Outcome::Failed {
            reason: "a script ended with exit code 3".into(),
            exit_code: Some(3)
        }
    );
    assert!(said.is_empty());
    assert_eq!(interpreter.rows.len(), 1);
    assert_eq!(interpreter.rows[0].result, RowResult::Failed);

    for (script, code) in [("exit 3", "3"), ("timeout", "-1"), ("broken", "-1")] {
        let mut a = bash("a", script);
        a["on_failure"] = json!("continue");
        let (outcome, said, interpreter) = run(json!([a, log("b", "@exit_code@")]));
        assert_eq!(outcome, succeeded());
        assert_eq!(said.last().unwrap(), &format!("b: {code}"));
        assert_eq!(interpreter.rows[0].result, RowResult::Failed);
    }
}

#[test]
fn a_script_is_tried_again() {
    let mut a = bash("a", "print x");
    a["step"]["retries"] = json!(2);
    for (failures, outcome, tries) in [
        (0, succeeded(), 1),
        (2, succeeded(), 3),
        (
            3,
            Outcome::Failed {
                reason: "a script ended with exit code 9".into(),
                exit_code: Some(9),
            },
            3,
        ),
    ] {
        let mut host = Fake {
            failures,
            ..Fake::default()
        };
        let (got, interpreter) = run_with(json!([a]), &mut host);
        assert_eq!(got, outcome);
        assert_eq!(interpreter.rows[0].tries, tries);
    }
}

#[test]
fn rows_of_other_systems_and_disabled_ones_are_skipped() {
    let mut off = bash("a", "exit 1");
    off["enabled"] = json!(false);
    let mut group = row(
        "b",
        json!({ "kind": "loop", "repeat": { "kind": "times", "times": 2 }, "rows": [log("c", "no")] }),
    );
    group["enabled"] = json!(false);
    let mut windows = bash("d", "exit 1");
    windows["step"]["shell"] = json!("powershell");
    let mut batch = bash("e", "exit 1");
    batch["step"]["shell"] = json!("batch");
    let (outcome, said, interpreter) = run(json!([off, group, windows, batch]));
    assert_eq!(outcome, succeeded());
    assert!(said.is_empty());
    assert_eq!(interpreter.rows.len(), 4);
    assert!(
        interpreter
            .rows
            .iter()
            .all(|r| r.result == RowResult::Skipped)
    );
}

#[test]
fn every_comparison() {
    for (value, comparison, other, holds) in [
        ("5", "equals", "5", true),
        ("5", "equals", "5.0", true),
        ("a", "equals", "A", false),
        ("a", "not_equals", "b", true),
        ("5", "not_equals", "05", false),
        ("abc", "contains", "b", true),
        ("abc", "contains", "x", false),
        ("abc", "not_contains", "x", true),
        ("abc", "not_contains", "b", false),
        ("11", "greater", "@limit@", true),
        ("9", "greater", "@limit@", false),
        ("x", "greater", "1", false),
        ("9", "less", "@limit@", true),
        ("10", "less", "@limit@", false),
        ("", "less", "1", false),
        (" ", "empty", "", true),
        ("a", "empty", "", false),
        ("a", "not_empty", "", true),
        ("", "not_empty", "", false),
    ] {
        let (_, said, _) = run(json!([
            row(
                "a",
                json!({ "kind": "set_variable", "variable": "v", "value": value })
            ),
            row(
                "b",
                json!({ "kind": "if", "condition": when("V", comparison, other),
                "then": [log("c", "yes")], "otherwise": [log("d", "no")] })
            ),
        ]));
        let want = if holds { "c: yes" } else { "d: no" };
        assert_eq!(said, [want], "{value} {comparison} {other}");
    }
}

#[test]
fn conditions_join_with_all_or_any() {
    for (join, holds) in [("all", false), ("any", true)] {
        let mut condition = when("limit", "equals", "10");
        condition["join"] = json!(join);
        condition["tests"]
            .as_array_mut()
            .unwrap()
            .push(json!({ "variable": "device_name", "comparison": "equals", "value": "other" }));
        let (outcome, said, _) = run(json!([row(
            "a",
            json!({ "kind": "if", "condition": condition, "then": [log("b", "yes")],
                "otherwise": null })
        ),]));
        assert_eq!(outcome, succeeded());
        assert_eq!(said.len(), usize::from(holds), "{join}");
    }
}

#[test]
fn loops_repeat_and_stop() {
    let (outcome, said, interpreter) = run(json!([
        row(
            "a",
            json!({ "kind": "loop", "repeat": { "kind": "times", "times": 3 },
            "rows": [log("b", "again")] })
        ),
        row(
            "c",
            json!({ "kind": "loop",
            "repeat": { "kind": "while", "condition": when("done", "not_equals", "yes") },
            "rows": [bash("d", "::outpost set done=yes")] })
        ),
    ]));
    assert_eq!(outcome, succeeded());
    assert_eq!(said, ["b: again", "b: again", "b: again"]);
    assert_eq!(interpreter.rows[1].rounds, 3);
    assert_eq!(interpreter.rows[3].rounds, 1);

    let (outcome, said, interpreter) = run(json!([row(
        "a",
        json!({ "kind": "loop",
            "repeat": { "kind": "while", "condition": when("limit", "equals", "10") },
            "rows": [log("b", "again")] })
    )]));
    let reason = "a loop did not end within 1000 rounds";
    assert_eq!(
        outcome,
        Outcome::Failed {
            reason: reason.into(),
            exit_code: None
        }
    );
    assert_eq!(said.len(), 1001);
    assert_eq!(said[1000], format!("a: {reason}"));
    assert_eq!(interpreter.rows[0].result, RowResult::Failed);
}

#[test]
fn a_task_waits_and_ends_with_a_message() {
    for (good, want) in [
        (true, Outcome::Succeeded("on ws-1".into())),
        (
            false,
            Outcome::Failed {
                reason: "on ws-1".into(),
                exit_code: None,
            },
        ),
    ] {
        let mut host = Fake::default();
        let end = json!({ "kind": "end_task", "succeeded": good, "message": "on @device_name@" });
        let (outcome, _) = run_with(
            json!([
                row("a", json!({ "kind": "wait", "seconds": 5 })),
                row(
                    "b",
                    json!({ "kind": "loop", "repeat": { "kind": "times", "times": 2 },
                    "rows": [row("c", end)] })
                ),
                log("d", "never"),
            ]),
            &mut host,
        );
        assert_eq!(outcome, want);
        assert_eq!(host.waited, 5);
        assert_eq!(host.log, ["c: on ws-1"]);
    }
}

#[test]
fn a_task_that_would_not_run_is_refused_where_it_is_wrong() {
    let deep = |depth: usize| {
        (0..depth).fold(log("x", "in"), |inner, i| {
            row(
                &format!("l{i}"),
                json!({ "kind": "loop",
                "repeat": { "kind": "times", "times": 1 }, "rows": [inner] }),
            )
        })
    };
    assert_eq!(document(json!([deep(8)])).problems(), []);
    let looped = |times: u32, rows: Value| {
        row(
            "a",
            json!({ "kind": "loop",
            "repeat": { "kind": "times", "times": times }, "rows": rows }),
        )
    };
    let change = |mut r: Value, name: &str, value: Value| {
        r["step"][name] = value;
        r
    };
    for (rows, at, why) in [
        (json!([log("a", "@nope@")]), "a", "no variable 'nope'"),
        (
            json!([row(
                "a",
                json!({ "kind": "if", "condition": when("nope", "empty", ""),
                "then": [log("b", "x")], "otherwise": null })
            )]),
            "a",
            "no variable 'nope'",
        ),
        (
            json!([row(
                "a",
                json!({ "kind": "if", "condition": when("limit", "empty", ""),
                "then": [], "otherwise": null })
            )]),
            "a",
            "has no rows",
        ),
        (
            json!([row(
                "a",
                json!({ "kind": "if", "condition": when("limit", "empty", ""),
                "then": [log("b", "x")], "otherwise": [] })
            )]),
            "a",
            "does not hold",
        ),
        (json!([looped(2, json!([]))]), "a", "has no rows"),
        (
            json!([looped(1001, json!([log("b", "x")]))]),
            "a",
            "1 to 1000",
        ),
        (json!([deep(9)]), "l0", "at most 8"),
        (json!([bash("a", " ")]), "a", "needs a script"),
        (
            json!([change(bash("a", "x"), "retries", json!(6))]),
            "a",
            "retries",
        ),
        (
            json!([change(bash("a", "x"), "timeout", json!(0))]),
            "a",
            "timeout",
        ),
        (
            json!([change(bash("a", "x"), "save_output_to", json!("NOW"))]),
            "a",
            "built in",
        ),
        (
            json!([row(
                "a",
                json!({ "kind": "set_variable", "variable": "1", "value": "" })
            )]),
            "a",
            "letters, digits",
        ),
        (
            json!([row("a", json!({ "kind": "wait", "seconds": 0 }))]),
            "a",
            "wait",
        ),
        (json!([log("a", "x"), log("a", "y")]), "a", "id of its own"),
    ] {
        let problems = document(rows.clone()).problems();
        assert_eq!(problems.len(), 1, "{rows}: {problems:?}");
        assert_eq!(problems[0].place, Place::Row(at.into()), "{rows}");
        assert!(problems[0].message.contains(why), "{:?}", problems[0]);
    }
    assert_eq!(document(json!([])).problems()[0].place, Place::Task);
    // A variable a script sets by printing it is known.
    let fine = json!([bash("a", "echo ::outpost set free=1"), log("b", "@free@")]);
    assert_eq!(document(fine).problems(), []);
    // A kind this version does not know is none.
    let unknown =
        json!({ "format": 1, "parameters": [], "rows": [row("a", json!({ "kind": "reboot" }))] });
    assert!(serde_json::from_value::<Document>(unknown).is_err());
}

#[test]
fn parameters_are_checked_and_filled_in() {
    let mut d = document(json!([log("a", "@limit@")]));
    let p = d.parameters[0].clone();
    assert_eq!(p.fill(None), Ok("10".into()));
    assert_eq!(p.fill(Some(" 1.5 ")), Ok("1.5".into()));
    assert!(p.fill(Some("ten")).is_err());
    assert!(p.fill(Some("")).is_err(), "required");
    d.parameters.push(p.clone());
    d.parameters[1].name = "LIMIT".into();
    assert_eq!(d.problems()[0].place, Place::Parameter(1));
    d.parameters[1].name = "other".into();
    d.parameters[1].secret = true;
    assert!(d.problems()[0].message.contains("no default"));
    d.parameters[1].default = None;
    d.parameters[1].kind = task::ParameterKind::YesNo;
    assert_eq!(d.problems(), []);
    assert!(d.parameters[1].fill(Some("maybe")).is_err());
    assert_eq!(d.parameters[1].fill(Some("yes")), Ok("yes".into()));
}
