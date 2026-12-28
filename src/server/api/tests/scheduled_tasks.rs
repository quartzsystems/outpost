// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Scheduled tasks: firing once, with whose permissions, and who may change
//! and see them.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::{
    Session,
    bed::{Bed, company},
};
use model::Role;
use serde_json::{Value, json};
use sqlx::PgPool;

impl Bed {
    fn work(&self) {
        tokio::spawn(self.app.state.rmm.clone().run());
    }

    async fn task(&self, content: Value) -> String {
        let task = json!({
            "name": "Tidy", "description": "", "systems": ["linux"], "timeout_seconds": 600,
            "content": content,
        });
        let task = self.ok(Method::POST, "/tasks", Some(task)).await;
        task["id"].as_str().unwrap().to_owned()
    }

    async fn plain(&self) -> String {
        self.task(json!({ "kind": "bash", "script": "echo hello" }))
            .await
    }

    async fn entry(&self, id: &Value) -> Value {
        let uri = format!("/scheduled-tasks/{}", id.as_str().unwrap());
        self.ok(Method::GET, &uri, None).await
    }

    async fn firings(&self, id: &Value) -> Vec<Value> {
        let uri = format!("/scheduled-tasks/{}/firings", id.as_str().unwrap());
        let list = self.ok(Method::GET, &uri, None).await;
        list["items"].as_array().unwrap().clone()
    }

    /// As if the time had come a while ago.
    async fn due(&self, id: &Value) {
        sqlx::query(
            "update rmm_scheduled_tasks set next_at = now() - interval '3 days' where id = $1::uuid",
        )
        .bind(id.as_str().unwrap())
        .execute(&self.app.pool)
        .await
        .unwrap();
    }

    /// Has the server look at once, by scheduling something else.
    async fn poke(&self) {
        let task = self.plain().await;
        let body = daily(&task, json!({ "kind": "all" }));
        self.ok(Method::POST, "/scheduled-tasks", Some(body)).await;
    }

    async fn until_entry(&self, id: &Value, ok: impl Fn(&Value) -> bool) -> Value {
        for _ in 0..200 {
            let entry = self.entry(id).await;
            if ok(&entry) {
                return entry;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("not within 5 seconds: {}", self.entry(id).await);
    }

    async fn status(&self, s: &Session, method: Method, uri: &str, body: Option<Value>) -> u16 {
        let uri = format!("/api/v1/rmm{uri}");
        self.app.send(method, &uri, body, s).await.status.as_u16()
    }
}

fn daily(task: &str, target: Value) -> Value {
    json!({
        "task_id": task, "target": target, "wait_seconds": 3600,
        "schedule": { "kind": "daily", "time": "02:00" }, "time_zone": "America/New_York",
    })
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn what_was_due_while_the_server_was_off_runs_once(pool: PgPool) {
    let bed = Bed::new(pool).await;
    bed.device(1).await;
    let task = bed.plain().await;
    let company = json!({ "kind": "company", "company_id": bed.company.id });
    let body = daily(&task, company);
    let entry = bed.ok(Method::POST, "/scheduled-tasks", Some(body)).await;
    assert_eq!(entry["name"], "Tidy");
    assert_eq!(entry["target_name"], "Acme");
    assert!(entry["next_at"].is_string() && entry["last_job"].is_null());
    let mut once = daily(&task, json!({ "kind": "all" }));
    once["name"] = json!("Only once");
    once["schedule"] = json!({ "kind": "once", "at": "2099-01-01T00:00" });
    let once = bed.ok(Method::POST, "/scheduled-tasks", Some(once)).await;

    // Two of them, as if two servers shared the database.
    bed.due(&entry["id"]).await;
    bed.due(&once["id"]).await;
    // A device that was added since then takes part.
    bed.device(2).await;
    bed.work();
    let other = bed.app.state.rmm.clone();
    tokio::spawn(async move { other.run().await });

    let after = bed
        .until_entry(&entry["id"], |e| !e["last_job"].is_null())
        .await;
    assert!(
        after["next_at"].as_str() > after["last_at"].as_str(),
        "{after}"
    );
    let firings = bed.firings(&entry["id"]).await;
    assert_eq!(firings.len(), 1);
    assert_eq!(firings[0]["job"]["short_id"], after["last_job"]["short_id"]);

    let uri = format!("/jobs?scheduled_task_id={}", entry["id"].as_str().unwrap());
    let jobs = bed.ok(Method::GET, &uri, None).await;
    assert_eq!(jobs["matching"], 1);
    assert_eq!(jobs["items"][0]["schedule"]["name"], "Tidy");
    assert_eq!(jobs["items"][0]["counts"]["queued"], 2);

    // It was for one time: it stays, as finished.
    let once = bed
        .until_entry(&once["id"], |e| !e["finished_at"].is_null())
        .await;
    assert!(once["next_at"].is_null() && !once["last_job"].is_null());

    // Due again, with devices that have not finished.
    bed.due(&entry["id"]).await;
    bed.poke().await;
    for _ in 0..200 {
        if bed.firings(&entry["id"]).await.len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let firings = bed.firings(&entry["id"]).await;
    assert_eq!(firings.len(), 2);
    assert!(firings[0]["job"].is_null());
    assert_eq!(firings[0]["reason"], "the time before had not finished");
    let jobs = bed.ok(Method::GET, &uri, None).await;
    assert_eq!(jobs["matching"], 1);
    let started = bed
        .actions()
        .await
        .iter()
        .filter(|a| *a == "job.create")
        .count();
    assert_eq!(started, 2);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn it_acts_with_the_permissions_of_whoever_saved_it(pool: PgPool) {
    let bed = Bed::new(pool).await;
    bed.device(1).await;
    let task = bed.plain().await;
    let companies = [bed.company.id.as_str()];
    let sam = bed
        .limited("sam@example.com", Role::Technician, &companies)
        .await;
    let target = json!({ "kind": "site", "site_id": bed.company.site });
    let body = Some(daily(&task, target));
    let uri = "/api/v1/rmm/scheduled-tasks";
    let res = bed.app.send(Method::POST, uri, body, &sam).await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.json());
    let entry = res.json();

    let users = bed.app.get_as("/api/v1/users", &bed.admin).await.1;
    let items = users["items"].as_array().or(users.as_array()).unwrap();
    let id = items
        .iter()
        .find(|u| u["email"] == "sam@example.com")
        .unwrap()["id"]
        .clone();
    let uri = format!("/api/v1/users/{}", id.as_str().unwrap());
    let gone = bed.app.send(Method::DELETE, &uri, None, &bed.admin).await;
    assert!(gone.status.is_success());

    bed.due(&entry["id"]).await;
    bed.work();
    let paused = bed.until_entry(&entry["id"], |e| e["paused"] == true).await;
    let reason = paused["pause_reason"].as_str().unwrap();
    assert!(
        reason.ends_with("who last saved it, was deleted"),
        "{reason}"
    );
    assert!(paused["last_job"].is_null() && paused["finished_at"].is_null());

    // Whoever resumes it answers for it from then on.
    let uri = format!("/scheduled-tasks/{}", entry["id"].as_str().unwrap());
    let resumed = bed.ok(Method::POST, &format!("{uri}/resume"), None).await;
    assert_eq!(resumed["paused"], false);
    assert!(resumed["next_at"].is_string() && resumed["pause_reason"].is_null());
    bed.due(&entry["id"]).await;
    bed.poke().await;
    bed.until_entry(&entry["id"], |e| !e["last_job"].is_null())
        .await;

    let paused = bed.ok(Method::POST, &format!("{uri}/pause"), None).await;
    assert!(paused["paused"] == true && paused["next_at"].is_null());
    bed.ok(Method::DELETE, &uri, None).await;
    assert_eq!(bed.status(&bed.admin, Method::GET, &uri, None).await, 404);
    let actions = bed.actions().await;
    for (action, times) in [
        ("scheduled_task.pause", 2),
        ("scheduled_task.resume", 1),
        ("scheduled_task.delete", 1),
    ] {
        assert_eq!(
            actions.iter().filter(|a| *a == action).count(),
            times,
            "{action}"
        );
    }
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn others_neither_see_nor_change_it(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let other = company(&bed.app, &bed.admin, "Globex").await;
    let task = bed.plain().await;
    let target = |id: &str| json!({ "kind": "company", "company_id": id });
    let body = daily(&task, target(&bed.company.id));
    let entry = bed
        .ok(Method::POST, "/scheduled-tasks", Some(body.clone()))
        .await;
    let uri = format!("/scheduled-tasks/{}", entry["short_id"]);

    let tess = bed
        .limited("tess@example.com", Role::Technician, &[&other.id])
        .await;
    let rae = bed
        .limited("rae@example.com", Role::ReadOnly, &[&bed.company.id])
        .await;
    for (who, sees, changes) in [(&tess, 404, 404), (&rae, 200, 403)] {
        assert_eq!(bed.status(who, Method::GET, &uri, None).await, sees);
        assert_eq!(
            bed.status(who, Method::PUT, &uri, Some(body.clone())).await,
            changes
        );
        for (method, uri) in [
            (Method::DELETE, uri.clone()),
            (Method::POST, format!("{uri}/pause")),
            (Method::POST, format!("{uri}/resume")),
        ] {
            assert_eq!(bed.status(who, method, &uri, None).await, changes);
        }
        let list = bed.app.get_as("/api/v1/rmm/scheduled-tasks", who).await.1;
        assert_eq!(
            list["items"].as_array().unwrap().len(),
            usize::from(sees == 200)
        );
    }
    // Not in another's company, nor everywhere.
    let post = |who, target| {
        let body = daily(&task, target);
        let bed = &bed;
        async move {
            bed.status(who, Method::POST, "/scheduled-tasks", Some(body))
                .await
        }
    };
    assert_eq!(post(&tess, target(&bed.company.id)).await, 404);
    assert_eq!(post(&tess, json!({ "kind": "all" })).await, 403);
    assert_eq!(post(&tess, target(&other.id)).await, 201);

    // A task that is scheduled stays.
    let task_uri = format!("/tasks/{task}");
    assert_eq!(
        bed.status(&bed.admin, Method::DELETE, &task_uri, None)
            .await,
        409
    );
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_secret_is_kept_until_it_ends_and_shown_to_nobody(pool: PgPool) {
    let bed = Bed::new(pool).await;
    bed.device(1).await;
    let parameter = |name: &str, secret: bool| {
        json!({ "name": name, "label": "", "kind": "text", "default": null,
                "required": true, "secret": secret })
    };
    let document = |parameters: Value| {
        json!({ "kind": "editor", "document": { "format": 1, "parameters": parameters, "rows": [
            { "id": "a", "name": "", "enabled": true, "on_failure": "fail",
              "step": { "kind": "log", "text": "hello" } },
        ] } })
    };
    let task = bed
        .task(document(json!([
            parameter("user", false),
            parameter("password", true)
        ])))
        .await;
    let mut body = daily(&task, json!({ "kind": "all" }));
    assert_eq!(
        bed.status(
            &bed.admin,
            Method::POST,
            "/scheduled-tasks",
            Some(body.clone())
        )
        .await,
        422
    );
    body["parameters"] = json!([
        { "name": "user", "value": "sam" }, { "name": "password", "value": "hunter2" },
    ]);
    let entry = bed
        .ok(Method::POST, "/scheduled-tasks", Some(body.clone()))
        .await;
    // Saved again without it.
    body["parameters"] = json!([{ "name": "user", "value": "kim" }]);
    let uri = format!("/scheduled-tasks/{}", entry["short_id"]);
    let saved = bed.ok(Method::PUT, &uri, Some(body.clone())).await;
    assert_eq!(saved["parameters"][0]["value"], "kim");
    assert!(saved["parameters"][1]["value"].is_null());

    bed.due(&entry["id"]).await;
    bed.work();
    let fired = bed
        .until_entry(&entry["id"], |e| !e["last_job"].is_null())
        .await;
    let sealed: bool = sqlx::query_scalar(
        "select (select secrets is not null from rmm_jobs)
            and (select secrets is not null from rmm_scheduled_tasks)",
    )
    .fetch_one(&bed.app.pool)
    .await
    .unwrap();
    assert!(sealed);
    let log: String = sqlx::query_scalar("select string_agg(detail::text, '') from audit_log")
        .fetch_one(&bed.app.pool)
        .await
        .unwrap();
    assert!(log.contains("kim") && !log.contains("hunter2"));
    let job = format!("/jobs/{}/cancel", fired["last_job"]["short_id"]);
    bed.ok(Method::POST, &job, None).await;

    // The task needs something new, which nobody has filled in.
    let task_uri = format!("/tasks/{task}");
    let mut changed = json!({
        "name": "Tidy", "description": "", "systems": ["linux"], "timeout_seconds": 600,
    });
    changed["content"] = document(json!([parameter("user", false), parameter("place", false)]));
    bed.ok(Method::PUT, &task_uri, Some(changed)).await;
    bed.due(&entry["id"]).await;
    bed.poke().await;
    let paused = bed.until_entry(&entry["id"], |e| e["paused"] == true).await;
    let reason = paused["pause_reason"].as_str().unwrap();
    assert!(reason.contains("place is required"), "{reason}");

    // Pinned to the first version, it goes on.
    body["version"] = json!(1);
    body["parameters"] = json!([{ "name": "user", "value": "kim" }]);
    let pinned = bed.ok(Method::PUT, &uri, Some(body)).await;
    assert_eq!(
        (&pinned["version"], &pinned["paused"]),
        (&json!(1), &json!(false))
    );
    bed.due(&entry["id"]).await;
    bed.poke().await;
    let before = fired["last_job"]["id"].clone();
    bed.until_entry(&entry["id"], |e| e["last_job"]["id"] != before)
        .await;
}
