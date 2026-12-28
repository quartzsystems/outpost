// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Jobs: reaching devices once, what they say of them, and who may start,
//! stop and see them.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::{
    Session,
    bed::{Bed, Watch, company},
};
use serde_json::{Value, json};
use sim::{Connection, Device, Machine, Received, now_ms};
use sqlx::PgPool;
use wire::{
    Queue, Record, Records, RowState, RunOutput, RunState, record, row_state, run_state::Kind,
    server_message::Body,
};

const SOON: Duration = Duration::from_secs(5);

fn state(run: &str, kind: Kind) -> RunState {
    RunState {
        run_id: run.into(),
        kind: kind.into(),
        at_ms: now_ms(),
        ..RunState::default()
    }
}

/// What a device keeps for the server, sent one after another.
struct Said {
    queue: u64,
    next: u64,
}

impl Said {
    fn new() -> Self {
        Self { queue: 7, next: 1 }
    }

    fn records(&mut self, bodies: Vec<record::Body>) -> Records {
        Records {
            queue: Queue::Runs.into(),
            queue_id: self.queue,
            records: bodies
                .into_iter()
                .map(|body| {
                    self.next += 1;
                    Record {
                        sequence: self.next - 1,
                        body: Some(body),
                    }
                })
                .collect(),
        }
    }

    async fn say(&mut self, c: &mut Connection, bodies: Vec<record::Body>) {
        let records = self.records(bodies);
        send_all(c, records).await;
    }
}

/// Sends records and waits until the server has them.
async fn send_all(c: &mut Connection, records: Records) {
    let last = records.records.last().unwrap().sequence;
    c.send(records).await.unwrap();
    loop {
        if let Body::Acknowledge(a) = c.next_within(SOON).await.unwrap()
            && a.queue() == Queue::Runs
            && a.sequence == last
        {
            return;
        }
    }
}

fn states(run: &str, kinds: &[Kind]) -> Vec<record::Body> {
    kinds
        .iter()
        .map(|k| record::Body::RunState(state(run, *k)))
        .collect()
}

fn output(run: &str, position: u64, row: &str, text: &str) -> record::Body {
    record::Body::RunOutput(RunOutput {
        run_id: run.into(),
        position,
        row_id: row.into(),
        text: text.into(),
    })
}

/// With the component's own work, which sends jobs and stores results.
async fn working(pool: PgPool) -> Bed {
    let bed = Bed::new(pool).await;
    tokio::spawn(bed.app.state.rmm.clone().run());
    bed
}

impl Bed {
    async fn task(&self, systems: &[&str]) -> String {
        let task = json!({
            "name": "Tidy", "description": "", "systems": systems, "timeout_seconds": 600,
            "content": { "kind": "bash", "script": "echo hello" },
        });
        let task = self.ok(Method::POST, "/tasks", Some(task)).await;
        task["id"].as_str().unwrap().to_owned()
    }

    async fn run(&self, task: &str, devices: &[&str]) -> Value {
        let body = json!({
            "task_id": task, "target": { "kind": "devices", "device_ids": devices },
        });
        self.ok(Method::POST, "/jobs", Some(body)).await
    }

    async fn runs(&self, job: &Value) -> Vec<Value> {
        let uri = format!("/jobs/{}/runs", job["id"].as_str().unwrap());
        let runs = self.ok(Method::GET, &uri, None).await;
        runs["items"].as_array().unwrap().clone()
    }

    async fn status(&self, s: &Session, method: Method, uri: &str, body: Option<Value>) -> u16 {
        let uri = format!("/api/v1/rmm{uri}");
        self.app.send(method, &uri, body, s).await.status.as_u16()
    }
}

async fn no_job(c: &mut Connection, device: &Device) {
    let silence = c.next_job(device, Duration::from_millis(400)).await;
    assert!(silence.is_err(), "{silence:?}");
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_job_reaches_its_device_and_its_result_is_stored_once(pool: PgPool) {
    let bed = working(pool).await;
    let device = bed.device(1).await;
    let mut c = device.connect_ready().await.unwrap();
    bed.until(&device.id, "online", |v| {
        v["agents"]["rmm"]["online"] == true
    })
    .await;
    let task = bed.task(&["linux"]).await;
    let mut watch = Watch::open(&bed.app, &bed.admin).await;

    let job = bed.run(&task, &[&device.id]).await;
    assert_eq!(
        job["started_by"]["name"].as_str().map(str::is_empty),
        Some(false)
    );
    let got = c.next_job(&device, SOON).await.unwrap();
    assert_eq!(got.content.task, "echo hello");
    assert_eq!(got.content.timeout_seconds, 600);
    assert_eq!(got.value("device_id"), Some(&*device.id));
    assert_eq!(got.value("company"), Some("Acme"));

    let run = got.run_id.as_str();
    let mut said = Said::new();
    said.say(&mut c, states(run, &[Kind::Held, Kind::Started]))
        .await;
    let event = watch.next_of("runs").await;
    assert_eq!(event["runs"][0]["status"], "running", "{event}");

    let uri = "/api/v1/rmm/runs/watch";
    let res = bed
        .app
        .send(
            Method::POST,
            uri,
            Some(json!({ "run_ids": [run] })),
            &bed.admin,
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    loop {
        if let Body::WatchRuns(w) = c.next_within(SOON).await.unwrap() {
            assert_eq!(w.run_ids, [run]);
            break;
        }
    }
    c.send(wire::LiveOutput {
        pieces: vec![RunOutput {
            run_id: run.into(),
            position: 0,
            row_id: String::new(),
            text: "hel".into(),
        }],
    })
    .await
    .unwrap();
    let event = watch.next_of("run_output").await;
    assert_eq!(event["pieces"][0]["text"], "hel");

    let mut end = state(run, Kind::Failed);
    end.exit_code = Some(3);
    end.output_bytes = 2_000_006;
    end.rows = vec![RowState {
        row_id: "a".into(),
        result: row_state::Result::Failed.into(),
        tries: 2,
        rounds: 1,
        exit_code: Some(3),
    }];
    let last = said.records(vec![
        output(run, 0, "a", "hello\n"),
        output(run, 2_000_000, "a", "end\0!\n"),
        record::Body::RunState(end),
    ]);
    send_all(&mut c, last.clone()).await;
    // The acknowledgement was lost: the same again changes nothing.
    send_all(&mut c, last).await;

    let view = bed.ok(Method::GET, &format!("/runs/{run}"), None).await;
    assert_eq!(
        (&view["status"], &view["exit_code"], &view["output_bytes"]),
        (&json!("failed"), &json!(3), &json!(2_000_006))
    );
    assert_eq!(view["rows"][0]["tries"], 2);
    let stored = bed
        .ok(Method::GET, &format!("/runs/{run}/output"), None)
        .await;
    let pieces: Vec<_> = stored["pieces"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["position"].as_i64().unwrap(), p["text"].as_str().unwrap()))
        .collect();
    assert_eq!(pieces, [(0, "hello\n"), (2_000_000, "end!\n")]);

    // Counts follow, and the job is over.
    loop {
        let event = watch.next_of("job_counts").await;
        if event["counts"]["failed"] == 1 {
            break;
        }
    }
    let uri = format!("/jobs/{}", job["short_id"]);
    let job = bed.ok(Method::GET, &uri, None).await;
    assert!(job["finished_at"].is_string(), "{job}");

    // What failed can be run again, there.
    let again = bed
        .ok(Method::POST, &format!("{uri}/run-again"), Some(json!({})))
        .await;
    assert_ne!(again["id"], job["id"]);
    let second = c.next_job(&device, SOON).await.unwrap();
    assert_ne!(second.run_id, run);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_job_waits_for_its_device_and_comes_until_it_is_confirmed(pool: PgPool) {
    let bed = working(pool).await;
    let device = bed.device(1).await;
    let task = bed.task(&["linux"]).await;
    let job = bed.run(&task, &[&device.id]).await;
    assert_eq!(bed.runs(&job).await[0]["status"], "queued");

    // It connects and is lost before it confirms.
    let mut c = device.connect_ready().await.unwrap();
    let first = c.next_job(&device, SOON).await.unwrap();
    c.close().await;
    let mut c = device.connect_ready().await.unwrap();
    let again = c.next_job(&device, SOON).await.unwrap();
    assert_eq!(first.run_id, again.run_id);
    Said::new()
        .say(&mut c, states(&again.run_id, &[Kind::Held]))
        .await;
    c.close().await;
    // Confirmed: it does not come again.
    let mut c = device.connect_ready().await.unwrap();
    no_job(&mut c, &device).await;
    assert_eq!(bed.runs(&job).await[0]["status"], "sent");
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_large_job_and_one_for_a_wrong_clock_arrive(pool: PgPool) {
    let bed = working(pool).await;
    let mut device = bed.device(1).await;
    device.clock_ms = Some(now_ms() + 3 * 86_400_000);
    let mut c = device.connect_ready().await.unwrap();
    let script = "# \"é\"\n".repeat(120_000);
    let task = json!({
        "name": "Long", "description": "", "systems": ["linux"], "timeout_seconds": 5,
        "content": { "kind": "bash", "script": script },
    });
    let task = bed.ok(Method::POST, "/tasks", Some(task)).await;
    bed.run(task["id"].as_str().unwrap(), &[&device.id]).await;
    let got: Received = c.next_job(&device, SOON).await.unwrap();
    assert_eq!(got.content.task, script);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn devices_that_cannot_run_it_are_skipped_or_expired(pool: PgPool) {
    let bed = working(pool).await;
    let (online, offline) = (bed.device(1).await, bed.device(2).await);
    let _c = online.connect_ready().await.unwrap();
    bed.until(&online.id, "online", |v| {
        v["agents"]["rmm"]["online"] == true
    })
    .await;

    let mac = bed.task(&["macos"]).await;
    let job = bed.run(&mac, &[&online.id]).await;
    let runs = bed.runs(&job).await;
    assert_eq!(runs[0]["status"], "skipped");
    assert_eq!(runs[0]["reason"], "the task is not for Linux");
    assert!(job["finished_at"].is_string());

    let task = bed.task(&["linux"]).await;
    let target = json!({ "kind": "company", "company_id": bed.company.id });
    let preview = json!({ "task_id": task, "target": target });
    let summary = bed.ok(Method::POST, "/jobs/preview", Some(preview)).await;
    assert_eq!(
        summary,
        json!({ "runs": 2, "offline": 1, "other_system": 0, "scripts_off": 0 })
    );
    let body = json!({ "task_id": task, "target": target, "wait_seconds": null });
    let job = bed.ok(Method::POST, "/jobs", Some(body)).await;
    assert_eq!(
        (&job["counts"]["queued"], &job["counts"]["expired"]),
        (&json!(1), &json!(1))
    );
    assert_eq!(job["target_name"], "Acme");

    // With Scripts off, the policy is named.
    let policies = bed.ok(Method::GET, "/policies", None).await;
    let default = policies["items"][0].clone();
    let uri = format!("/policies/{}", default["id"].as_str().unwrap());
    let mut body = json!({});
    for key in [
        "name",
        "description",
        "monitoring",
        "remote_access",
        "patching",
        "terminal",
    ] {
        body[key] = default[key].clone();
    }
    body["scripts"] = json!(false);
    bed.ok(Method::PUT, &uri, Some(body)).await;
    let job = bed.run(&task, &[&offline.id]).await;
    let reason = bed.runs(&job).await[0]["reason"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(reason.contains("Scripts off") && reason.contains(default["name"].as_str().unwrap()));
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_job_is_cancelled(pool: PgPool) {
    let bed = working(pool).await;
    let (busy, away) = (bed.device(1).await, bed.device(2).await);
    let mut c = busy.connect_ready().await.unwrap();
    let task = bed.task(&["linux"]).await;
    let job = bed.run(&task, &[&busy.id, &away.id]).await;
    let run = c.next_job(&busy, SOON).await.unwrap().run_id;
    let mut said = Said::new();
    said.say(&mut c, states(&run, &[Kind::Held, Kind::Started]))
        .await;

    let uri = format!("/jobs/{}/cancel", job["short_id"]);
    let job = bed.ok(Method::POST, &uri, None).await;
    assert_eq!(
        (&job["counts"]["cancelled"], &job["counts"]["running"]),
        (&json!(1), &json!(1))
    );
    let told = async |c: &mut Connection| loop {
        if let Body::CancelRun(cancel) = c.next_within(SOON).await.unwrap() {
            break cancel.run_id;
        }
    };
    assert_eq!(told(&mut c).await, run);
    // It did not hear: told again when it is back.
    c.close().await;
    let mut c = busy.connect_ready().await.unwrap();
    assert_eq!(told(&mut c).await, run);
    said.say(&mut c, states(&run, &[Kind::Cancelled])).await;
    let runs = bed.runs(&job).await;
    assert!(runs.iter().all(|r| r["status"] == "cancelled"), "{runs:?}");
    // The one that was away never gets it.
    let mut c = away.connect_ready().await.unwrap();
    no_job(&mut c, &away).await;
    let actions = bed.actions().await;
    assert_eq!(actions.iter().filter(|a| *a == "job.cancel").count(), 1);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_secret_goes_to_the_device_and_nowhere_else(pool: PgPool) {
    const SECRET: &str = "hunter2-and-more";
    let bed = working(pool).await;
    let device = bed.device(1).await;
    let mut c = device.connect_ready().await.unwrap();
    let task = json!({
        "name": "Join", "description": "", "systems": ["linux"], "timeout_seconds": 5,
        "content": { "kind": "editor", "document": { "format": 1,
            "parameters": [
                { "name": "user", "label": "", "kind": "text", "default": null,
                  "required": true, "secret": false },
                { "name": "password", "label": "Password", "kind": "text", "default": null,
                  "required": true, "secret": true },
            ],
            "rows": [{ "id": "a", "name": "", "enabled": true, "on_failure": "fail",
                       "step": { "kind": "log", "text": "@user@" } }],
        } },
    });
    let task = bed.ok(Method::POST, "/tasks", Some(task)).await;
    let mut body = json!({
        "task_id": task["id"], "target": { "kind": "devices", "device_ids": [device.id] },
        "parameters": [{ "name": "user", "value": "sam" }],
    });
    let refused = bed
        .app
        .send(
            Method::POST,
            "/api/v1/rmm/jobs",
            Some(body.clone()),
            &bed.admin,
        )
        .await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(refused.json()["problems"][0]["parameter"], 1);

    body["parameters"] = json!([
        { "name": "user", "value": "sam" }, { "name": "password", "value": SECRET },
    ]);
    let job = bed.ok(Method::POST, "/jobs", Some(body)).await;
    let got = c.next_job(&device, SOON).await.unwrap();
    assert_eq!(
        (got.value("user"), got.value("password")),
        (Some("sam"), Some(SECRET))
    );
    assert!(
        got.content
            .variables
            .iter()
            .any(|v| v.name == "password" && v.secret)
    );

    assert_eq!(job["parameters"][1]["value"], Value::Null);
    assert_eq!(job["parameters"][0]["value"], "sam");
    let everywhere = "select coalesce(string_agg(detail::text, ''), '') from audit_log
                      union all select coalesce(string_agg(j::text, ''), '') from rmm_jobs j
                      union all select coalesce(string_agg(r::text, ''), '') from rmm_job_runs r";
    let texts: Vec<String> = sqlx::query_scalar(everywhere)
        .fetch_all(&bed.app.pool)
        .await
        .unwrap();
    assert!(texts.iter().all(|t| !t.contains(SECRET)));
    let sealed = "select secrets from rmm_jobs";
    let before: Option<Vec<u8>> = sqlx::query_scalar(sealed)
        .fetch_one(&bed.app.pool)
        .await
        .unwrap();
    assert!(before.is_some());
    Said::new()
        .say(&mut c, states(&got.run_id, &[Kind::Held, Kind::Failed]))
        .await;
    let after: Option<Vec<u8>> = sqlx::query_scalar(sealed)
        .fetch_one(&bed.app.pool)
        .await
        .unwrap();
    assert_eq!(after, None);

    // Again, it has to be given again.
    let uri = format!("/jobs/{}/run-again", job["id"].as_str().unwrap());
    let status = bed
        .status(&bed.admin, Method::POST, &uri, Some(json!({})))
        .await;
    assert_eq!(status, 422);
    let given = json!({ "parameters": [{ "name": "password", "value": "other" }] });
    bed.ok(Method::POST, &uri, Some(given)).await;
    let got = c.next_job(&device, SOON).await.unwrap();
    assert_eq!(
        (got.value("user"), got.value("password")),
        (Some("sam"), Some("other"))
    );
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn another_companys_jobs_do_not_exist(pool: PgPool) {
    use model::Role::{Manager, ReadOnly, Technician};
    let bed = working(pool).await;
    let other = company(&bed.app, &bed.admin, "Other").await;
    let mine = bed.device(1).await;
    let token = bed.token_with(&other, json!({})).await.1;
    let theirs = Device::enroll(&bed.server, &token, &Machine::number(2))
        .await
        .unwrap();
    let sam = bed
        .limited("sam@example.com", Technician, &[bed.company.id.as_str()])
        .await;
    let task = bed.task(&["linux"]).await;
    let job = bed.run(&task, &[&theirs.id]).await;
    let both = bed.run(&task, &[&mine.id, &theirs.id]).await;
    let run = bed.runs(&job).await[0]["id"].as_str().unwrap().to_owned();
    let id = job["id"].as_str().unwrap();

    for (method, uri) in [
        (Method::GET, format!("/jobs/{id}")),
        (Method::GET, format!("/jobs/{id}/runs")),
        (Method::POST, format!("/jobs/{id}/cancel")),
        (Method::GET, format!("/runs/{run}")),
        (Method::GET, format!("/runs/{run}/output")),
        (Method::POST, format!("/runs/{run}/cancel")),
        (Method::GET, format!("/devices/{}/runs", theirs.id)),
    ] {
        assert_eq!(bed.status(&sam, method, &uri, None).await, 404, "{uri}");
    }
    let new = |target: Value| Some(json!({ "task_id": task, "target": target }));
    for target in [
        json!({ "kind": "devices", "device_ids": [mine.id, theirs.id] }),
        json!({ "kind": "company", "company_id": other.id }),
        json!({ "kind": "site", "site_id": other.site }),
    ] {
        let uri = "/jobs";
        assert_eq!(bed.status(&sam, Method::POST, uri, new(target)).await, 404);
    }
    let all = new(json!({ "kind": "all" }));
    assert_eq!(bed.status(&sam, Method::POST, "/jobs", all).await, 403);

    // Of one for both, they see and cancel their part.
    let (_, list) = bed.app.get_as("/api/v1/rmm/jobs", &sam).await;
    assert_eq!(
        (&list["matching"], &list["items"][0]["counts"]["queued"]),
        (&json!(1), &json!(1))
    );
    let uri = format!("/jobs/{}/cancel", both["id"].as_str().unwrap());
    assert_eq!(bed.status(&sam, Method::POST, &uri, None).await, 200);
    let mut statuses: Vec<_> = bed
        .runs(&both)
        .await
        .iter()
        .map(|r| r["status"].to_string())
        .collect();
    statuses.sort();
    assert_eq!(statuses, ["\"cancelled\"", "\"queued\""]);

    // Seeing is not running.
    let reader = bed
        .limited("rae@example.com", ReadOnly, &[bed.company.id.as_str()])
        .await;
    let here = json!({ "kind": "company", "company_id": bed.company.id });
    assert_eq!(
        bed.status(&reader, Method::POST, "/jobs", new(here.clone()))
            .await,
        403
    );
    let manager = bed
        .limited("mo@example.com", Manager, &[bed.company.id.as_str()])
        .await;
    assert_eq!(
        bed.status(&manager, Method::POST, "/jobs", new(here)).await,
        201
    );
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_device_cannot_speak_for_another_and_its_archiving_ends_its_runs(pool: PgPool) {
    let bed = working(pool).await;
    let (one, two) = (bed.device(1).await, bed.device(2).await);
    let task = bed.task(&["linux"]).await;
    let job = bed.run(&task, &[&one.id]).await;
    let run = bed.runs(&job).await[0]["id"].as_str().unwrap().to_owned();
    let mut c = two.connect_ready().await.unwrap();
    Said::new()
        .say(&mut c, {
            let mut all = states(&run, &[Kind::Succeeded]);
            all.push(output(&run, 0, "", "forged"));
            all
        })
        .await;
    let view = bed.ok(Method::GET, &format!("/runs/{run}"), None).await;
    assert_eq!(
        (&view["status"], &view["output_bytes"]),
        (&json!("queued"), &json!(0))
    );

    bed.ok(Method::POST, &format!("/devices/{}/archive", one.id), None)
        .await;
    let view = bed.ok(Method::GET, &format!("/runs/{run}"), None).await;
    assert_eq!(view["status"], "cancelled");
    assert_eq!(view["reason"], "the device was archived");
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_run_its_device_refuses_has_failed(pool: PgPool) {
    let bed = working(pool).await;
    let (device, other) = (bed.device(1).await, bed.device(2).await);
    let task = bed.task(&["linux"]).await;
    let job = bed.run(&task, &[&device.id]).await;
    let run = bed.runs(&job).await[0]["id"].as_str().unwrap().to_owned();
    let refused = wire::CommandRefused {
        purpose: wire::command_refused::Purpose::Job.into(),
        id: run.clone(),
        reason: "the signature is wrong".into(),
    };
    // Of another device it means nothing.
    let mut c = other.connect_ready().await.unwrap();
    c.send(refused.clone()).await.unwrap();
    let mut c = device.connect_ready().await.unwrap();
    c.next_job(&device, SOON).await.unwrap();
    assert_eq!(bed.runs(&job).await[0]["status"], "queued");
    c.send(refused).await.unwrap();
    for _ in 0..100 {
        let view = bed.runs(&job).await[0].clone();
        if view["status"] == "failed" {
            assert_eq!(
                view["reason"],
                "the device refused it: the signature is wrong"
            );
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("not failed");
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn how_long_output_is_kept_can_be_set(pool: PgPool) {
    let bed = working(pool).await;
    let settings = bed.ok(Method::GET, "/task-settings", None).await;
    assert_eq!(settings, json!({ "output_days": 90 }));
    let uri = "/task-settings";
    let set = |days: u32| Some(json!({ "output_days": days }));
    bed.ok(Method::PUT, uri, set(30)).await;
    assert_eq!(
        bed.ok(Method::GET, uri, None).await,
        json!({ "output_days": 30 })
    );
    assert_eq!(bed.status(&bed.admin, Method::PUT, uri, set(0)).await, 422);
    assert_eq!(
        bed.actions()
            .await
            .iter()
            .filter(|a| *a == "settings.update")
            .count(),
        2
    );
}
