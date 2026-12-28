// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Tasks and their versions, and who may change them.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use axum::http::{Method, StatusCode};
use common::{Session, bed::Bed};
use serde_json::{Value, json};
use sqlx::PgPool;

fn bash(name: &str, script: &str) -> Value {
    json!({
        "name": name, "description": "", "systems": ["linux", "macos"], "timeout_seconds": 600,
        "content": { "kind": "bash", "script": script },
    })
}

fn row(id: &str, step: Value) -> Value {
    json!({ "id": id, "name": "", "enabled": true, "on_failure": "fail", "step": step })
}

fn editor(name: &str, parameters: Value, rows: Value) -> Value {
    json!({
        "name": name, "description": "", "systems": ["windows", "linux"], "timeout_seconds": 60,
        "content": { "kind": "editor", "document": {
            "format": 1, "parameters": parameters, "rows": rows,
        } },
    })
}

async fn send(
    bed: &Bed,
    s: &Session,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let uri = format!("/api/v1/rmm{uri}");
    let res = bed.app.send(method, &uri, body, s).await;
    let json = if res.status == StatusCode::NO_CONTENT {
        Value::Null
    } else {
        res.json()
    };
    (res.status, json)
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn every_save_is_a_version_that_can_be_restored(pool: PgPool) {
    let bed = Bed::new(pool).await;
    assert_eq!(
        bed.ok(Method::GET, "/tasks", None).await["items"],
        json!([])
    );
    let task = bed
        .ok(Method::POST, "/tasks", Some(bash("Tidy", "echo 1")))
        .await;
    let short = task["short_id"].as_i64().unwrap();
    assert_eq!(task["version"], 1);

    // The same again is no new version; another kind is refused.
    let uri = format!("/tasks/{short}");
    let same = bed
        .ok(Method::PUT, &uri, Some(bash("Tidy", "echo 1")))
        .await;
    assert_eq!(same["version"], 1);
    let saved = bed
        .ok(Method::PUT, &uri, Some(bash("Tidy up", "echo 2")))
        .await;
    assert_eq!(
        (&saved["version"], &saved["name"]),
        (&json!(2), &json!("Tidy up"))
    );
    let mut batch = bash("Tidy", "dir");
    batch["systems"] = json!(["windows"]);
    batch["content"]["kind"] = json!("batch");
    let (status, _) = send(&bed, &bed.admin, Method::PUT, &uri, Some(batch)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    let old = bed
        .ok(Method::GET, &format!("{uri}/versions/1"), None)
        .await;
    assert_eq!(
        old["content"],
        json!({ "kind": "bash", "script": "echo 1" })
    );
    let restored = bed
        .ok(Method::POST, &format!("{uri}/versions/1/restore"), None)
        .await;
    assert_eq!(restored["version"], 3);
    assert_eq!(restored["restored_from"], 1);
    assert_eq!(restored["content"], old["content"]);
    let versions = bed.ok(Method::GET, &format!("{uri}/versions"), None).await;
    let numbers: Vec<_> = versions["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["version"].as_i64().unwrap())
        .collect();
    assert_eq!(numbers, [3, 2, 1]);

    let copy = bed
        .ok(Method::POST, &format!("{uri}/duplicate"), None)
        .await;
    assert_eq!(copy["name"], "Tidy (copy)");
    assert_ne!(copy["id"], task["id"]);
    let list = bed.ok(Method::GET, "/tasks", None).await;
    assert_eq!(list["items"].as_array().unwrap().len(), 2);
    assert_eq!(list["items"][0]["kind"], "bash");

    // A deleted one is gone, but what ran can still be read.
    let (status, _) = send(&bed, &bed.admin, Method::DELETE, &uri, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = send(&bed, &bed.admin, Method::GET, &uri, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    bed.ok(Method::GET, &format!("{uri}/versions/2"), None)
        .await;
    let actions = bed.actions().await;
    let of_tasks: Vec<_> = actions.iter().filter(|a| a.starts_with("task.")).collect();
    assert_eq!(
        of_tasks,
        [
            "task.create",
            "task.update",
            "task.update",
            "task.create",
            "task.delete"
        ]
    );
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_document_that_would_not_run_is_refused_with_the_place(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let parameters = json!([
        { "name": "drive", "label": "Drive", "kind": "text", "default": null,
          "required": true, "secret": false },
        { "name": "bad name", "label": "", "kind": "text", "default": null,
          "required": false, "secret": false },
    ]);
    let rows = json!([
        row("a", json!({ "kind": "log", "text": "on @drive@" })),
        row("b", json!({ "kind": "log", "text": "@nobody@" })),
        row(
            "c",
            json!({ "kind": "loop", "repeat": { "kind": "times", "times": 3 }, "rows": [] })
        ),
    ]);
    let body = editor("Check", parameters, rows);
    let (status, problem) = send(&bed, &bed.admin, Method::POST, "/tasks", Some(body)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{problem}");
    let places: Vec<_> = problem["problems"]
        .as_array()
        .unwrap_or_else(|| panic!("no places: {problem}"))
        .iter()
        .map(|p| (p["row"].clone(), p["parameter"].clone()))
        .collect();
    assert!(places.contains(&(json!("b"), Value::Null)), "{problem}");
    assert!(places.contains(&(json!("c"), Value::Null)), "{problem}");
    assert!(places.contains(&(Value::Null, json!(1))), "{problem}");
    assert!(!places.contains(&(json!("a"), Value::Null)), "{problem}");

    // A kind of row the format does not know.
    let rows = json!([row("a", json!({ "kind": "restart" }))]);
    let (status, _) = send(
        &bed,
        &bed.admin,
        Method::POST,
        "/tasks",
        Some(editor("Check", json!([]), rows)),
    )
    .await;
    assert!(status.is_client_error());

    let rows = json!([row("a", json!({ "kind": "log", "text": "hello" }))]);
    let saved = bed
        .ok(
            Method::POST,
            "/tasks",
            Some(editor("Check", json!([]), rows.clone())),
        )
        .await;
    assert_eq!(saved["content"]["document"]["rows"], rows);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_large_script_is_taken_and_a_larger_one_is_not(pool: PgPool) {
    let bed = Bed::new(pool).await;
    // A quote is two characters in JSON.
    let most = "\"".repeat(1 << 20);
    bed.ok(Method::POST, "/tasks", Some(bash("Large", &most)))
        .await;
    let (status, _) = send(
        &bed,
        &bed.admin,
        Method::POST,
        "/tasks",
        Some(bash("Larger", &format!("{most}x"))),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn changing_tasks_needs_the_permission_and_every_company(pool: PgPool) {
    use model::Role::{Manager, Technician};
    let bed = Bed::new(pool).await;
    let task = bed
        .ok(Method::POST, "/tasks", Some(bash("Tidy", "true")))
        .await;
    let uri = format!("/tasks/{}", task["id"].as_str().unwrap());
    let company = bed.company.id.clone();
    let limited = bed
        .limited("mo@example.com", Manager, &[company.as_str()])
        .await;
    bed.app
        .create_user("tia@example.com", common::bed::PW, Technician)
        .await;
    let technician = bed.app.login("tia@example.com", common::bed::PW).await;
    bed.app
        .create_user("max@example.com", common::bed::PW, Manager)
        .await;
    let manager = bed.app.login("max@example.com", common::bed::PW).await;

    for s in [&limited, &technician] {
        for (method, uri, body) in [
            (Method::POST, "/tasks".to_owned(), Some(bash("New", "true"))),
            (Method::PUT, uri.clone(), Some(bash("New", "true"))),
            (Method::POST, format!("{uri}/duplicate"), None),
            (Method::POST, format!("{uri}/versions/1/restore"), None),
            (Method::DELETE, uri.clone(), None),
        ] {
            let (status, _) = send(&bed, s, method.clone(), &uri, body).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
        }
        // They run them, so they see them.
        let (status, _) = send(&bed, s, Method::GET, &uri, None).await;
        assert_eq!(status, StatusCode::OK);
    }
    let (status, _) = send(&bed, &manager, Method::PUT, &uri, Some(bash("New", "true"))).await;
    assert_eq!(status, StatusCode::OK);
}
