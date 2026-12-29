// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Groups of devices: who is in them, who may change and see them, and what
//! they are used for.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

use axum::http::Method;
use common::{
    Session,
    bed::{Bed, Watch, company, site},
};
use model::Role;
use serde_json::{Value, json};
use sqlx::PgPool;

fn group(name: &str, scope: Value, rules: Value) -> Value {
    json!({ "name": name, "description": "", "scope": scope, "rules": rules })
}

fn rules(conditions: Value) -> Value {
    json!({ "format": 1, "match": "all", "conditions": conditions, "groups": [] })
}

fn firefox() -> Value {
    rules(
        json!([{ "field": "software", "op": "has", "name_op": "contains", "name": "firefox",
                  "version": null }]),
    )
}

fn id(v: &Value) -> &str {
    v["id"].as_str().unwrap()
}

impl Bed {
    async fn code(
        &self,
        s: &Session,
        method: Method,
        uri: &str,
        body: Option<Value>,
    ) -> (u16, Value) {
        let uri = format!("/api/v1/rmm{uri}");
        let res = self.app.send(method, &uri, body, s).await;
        let body = if res.status.as_u16() == 204 {
            Value::Null
        } else {
            res.json()
        };
        (res.status.as_u16(), body)
    }

    async fn new_group(&self, body: Value) -> Value {
        self.ok(Method::POST, "/groups", Some(body)).await
    }

    /// The names of a group's devices, as somebody sees them.
    async fn members(&self, s: &Session, group: &Value) -> Vec<String> {
        let uri = format!("/devices?group_id={}", id(group));
        let (status, page) = self.code(s, Method::GET, &uri, None).await;
        assert_eq!(status, 200, "{page}");
        let items = page["items"].as_array().unwrap();
        assert_eq!(page["total"], items.len());
        items
            .iter()
            .map(|d| d["id"].as_str().unwrap().to_owned())
            .collect()
    }

    async fn change(&self, s: &Session, group: &Value, how: &str, devices: &[&str]) -> u16 {
        let uri = format!("/groups/{}/{how}", id(group));
        let body = json!({ "device_ids": devices });
        self.code(s, Method::POST, &uri, Some(body)).await.0
    }
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_dynamic_group_gains_a_device_soon_after_its_report(pool: PgPool) {
    let bed = Bed::new(pool).await;
    tokio::spawn(bed.app.state.rmm.clone().run());
    let device = bed.device(1).await;
    let device_id = device.id.to_string();
    let scopes = [
        json!({ "kind": "all" }),
        json!({ "kind": "company", "company_id": bed.company.id }),
        json!({ "kind": "site", "site_id": bed.company.site }),
    ];
    let mut groups = Vec::new();
    for scope in scopes {
        let made = bed.new_group(group("Firefox", scope, firefox())).await;
        assert_eq!(
            (&made["kind"], &made["devices"]),
            (&json!("dynamic"), &json!(0))
        );
        groups.push(made);
    }
    let globex = company(&bed.app, &bed.admin, "Globex").await;
    let scope = json!({ "kind": "company", "company_id": globex.id });
    let elsewhere = bed.new_group(group("Firefox", scope, firefox())).await;

    let mut watch = Watch::open(&bed.app, &bed.admin).await;
    let mut c = device.connect(signing::Role::Rmm).await.unwrap();
    c.send(wire::InventoryPart {
        sha256: vec![7; 32],
        index: 0,
        last: true,
        hardware: Some(wire::Hardware::default()),
        software: vec![wire::Software {
            name: "Mozilla Firefox".into(),
            version: "128.0".into(),
            ..wire::Software::default()
        }],
    })
    .await
    .unwrap();
    let start = Instant::now();
    // Their rules may be gone through one after the other.
    let mut told = HashSet::new();
    while told.len() < groups.len() {
        let event = watch.next_of("group_members").await;
        let ids = event["group_ids"].as_array().unwrap();
        told.extend(ids.iter().map(ToString::to_string));
    }
    assert!(start.elapsed() < Duration::from_secs(5));
    for g in &groups {
        assert_eq!(
            bed.members(&bed.admin, g).await,
            std::slice::from_ref(&device_id)
        );
    }
    assert!(bed.members(&bed.admin, &elsewhere).await.is_empty());
    let of = bed
        .ok(Method::GET, &format!("/devices/{device_id}/groups"), None)
        .await;
    assert_eq!(of["items"].as_array().unwrap().len(), 3);

    // The preview says the same without saving, and rules change at once.
    let body = json!({ "scope": { "kind": "all" }, "rules": firefox() });
    let preview = bed.ok(Method::POST, "/groups/preview", Some(body)).await;
    assert_eq!(
        (&preview["matching"], id(&preview["items"][0])),
        (&json!(1), &*device_id)
    );
    let none = rules(json!([{ "field": "name", "op": "is", "value": "nobody" }]));
    let uri = format!("/groups/{}", groups[0]["short_id"]);
    let body = group("Nobody", json!({ "kind": "all" }), none);
    let saved = bed.ok(Method::PUT, &uri, Some(body)).await;
    assert_eq!(
        (&saved["name"], &saved["devices"]),
        (&json!("Nobody"), &json!(0))
    );
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_static_group_holds_what_was_put_in_it(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let (a, b) = (bed.device(1).await, bed.device(2).await);
    let (a, b) = (a.id.to_string(), b.id.to_string());
    let scope = json!({ "kind": "site", "site_id": bed.company.site });
    let g = bed
        .new_group(group("Chosen", scope.clone(), Value::Null))
        .await;
    assert_eq!(g["site_name"], "Head office");
    let admin = &bed.admin;
    assert_eq!(bed.change(admin, &g, "devices", &[&a, &b]).await, 204);
    assert_eq!(bed.change(admin, &g, "devices", &[&a]).await, 204);
    assert_eq!(bed.members(admin, &g).await.len(), 2);
    assert_eq!(bed.change(admin, &g, "devices/remove", &[&a]).await, 204);
    assert_eq!(bed.members(admin, &g).await, std::slice::from_ref(&b));

    // Outside its scope, and no device at all.
    let branch = site(&bed.app, admin, &bed.company.id, "Branch").await;
    let moved = Some(json!({ "site_id": branch }));
    bed.ok(Method::PATCH, &format!("/devices/{a}"), moved).await;
    assert_eq!(bed.change(admin, &g, "devices", &[&a]).await, 422);
    assert_eq!(bed.change(admin, &g, "devices", &[]).await, 422);
    assert_eq!(
        bed.change(admin, &g, "devices", &[&bed.company.id]).await,
        404
    );

    // It stays static, and rules decide for a dynamic one.
    let uri = format!("/groups/{}", id(&g));
    let body = group("Chosen", scope.clone(), firefox());
    assert_eq!(bed.code(admin, Method::PUT, &uri, Some(body)).await.0, 422);
    let d = bed.new_group(group("Rules", scope, firefox())).await;
    assert_eq!(bed.change(admin, &d, "devices", &[&b]).await, 409);
    let actions = bed.actions().await;
    let mine: Vec<_> = actions
        .iter()
        .filter(|a| a.starts_with("device_group."))
        .collect();
    // Adding one that was in it already is nothing to record.
    assert_eq!(
        mine,
        [
            "device_group.create",
            "device_group.add_devices",
            "device_group.remove_devices",
            "device_group.create"
        ]
    );
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn nobody_sees_through_a_group_what_they_cannot_access(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let ours = bed.device(1).await.id.to_string();
    let globex = company(&bed.app, &bed.admin, "Globex").await;
    let token = bed.token_with(&globex, json!({})).await.1;
    let theirs = sim::Device::enroll(&bed.server, &token, &sim::Machine::number(2))
        .await
        .unwrap()
        .id
        .to_string();
    let all = json!({ "kind": "all" });
    let everyone = bed
        .new_group(group("Everyone", all.clone(), Value::Null))
        .await;
    let admin = &bed.admin;
    assert_eq!(
        bed.change(admin, &everyone, "devices", &[&ours, &theirs])
            .await,
        204
    );
    let scope = |c: &str| json!({ "kind": "company", "company_id": c });
    let hidden = bed
        .new_group(group("Theirs", scope(&globex.id), Value::Null))
        .await;

    let tech = bed
        .limited("tech@example.com", Role::Technician, &[&bed.company.id])
        .await;
    let list = bed.code(&tech, Method::GET, "/groups", None).await.1;
    let items = list["items"].as_array().unwrap();
    assert_eq!((items.len(), &items[0]["devices"]), (1, &json!(1)));
    assert_eq!(
        bed.members(&tech, &everyone).await,
        std::slice::from_ref(&ours)
    );
    for uri in [
        format!("/groups/{}", id(&hidden)),
        format!("/groups/{}/used-by", id(&hidden)),
        format!("/devices?group_id={}", id(&hidden)),
        format!("/devices/{theirs}/groups"),
    ] {
        assert_eq!(
            bed.code(&tech, Method::GET, &uri, None).await.0,
            404,
            "{uri}"
        );
    }

    // They change groups of their company, and none of all companies.
    assert_eq!(
        bed.change(&tech, &everyone, "devices/remove", &[&ours])
            .await,
        403
    );
    let post =
        async |s: &Session, body: Value| bed.code(s, Method::POST, "/groups", Some(body)).await;
    assert_eq!(
        post(&tech, group("Mine", all.clone(), Value::Null)).await.0,
        403
    );
    assert_eq!(
        post(&tech, group("Mine", scope(&globex.id), Value::Null))
            .await
            .0,
        404
    );
    let (status, mine) = post(&tech, group("Mine", scope(&bed.company.id), Value::Null)).await;
    assert_eq!(status, 201);
    assert_eq!(bed.change(&tech, &mine, "devices", &[&theirs]).await, 404);
    assert_eq!(bed.change(&tech, &mine, "devices", &[&ours]).await, 204);
    let names = |g: &Value| rules(json!([{ "field": "group", "op": "is", "id": g["id"] }]));
    let (status, _) = post(&tech, group("Peek", scope(&bed.company.id), names(&hidden))).await;
    assert_eq!(status, 422);
    let reader = bed
        .limited("read@example.com", Role::ReadOnly, &[&bed.company.id])
        .await;
    assert_eq!(
        bed.members(&reader, &mine).await,
        std::slice::from_ref(&ours)
    );
    assert_eq!(
        bed.change(&reader, &mine, "devices/remove", &[&ours]).await,
        403
    );
    let (status, _) = post(&reader, group("No", scope(&bed.company.id), Value::Null)).await;
    assert_eq!(status, 403);

    // Tasks: a group of all companies needs access to all of them.
    let task = json!({
        "name": "Tidy", "description": "", "systems": ["linux"], "timeout_seconds": 600,
        "content": { "kind": "bash", "script": "true" },
    });
    let task = bed.ok(Method::POST, "/tasks", Some(task)).await;
    let run = |g: &Value| {
        json!({ "task_id": task["id"], "wait_seconds": 3600,
                                  "target": { "kind": "group", "group_id": g["id"] } })
    };
    let (status, job) = bed
        .code(&tech, Method::POST, "/jobs", Some(run(&mine)))
        .await;
    assert_eq!(
        (status, &job["target"], &job["target_name"]),
        (201, &json!("group"), &json!("Mine"))
    );
    assert_eq!(
        bed.code(&tech, Method::POST, "/jobs", Some(run(&everyone)))
            .await
            .0,
        403
    );
    assert_eq!(
        bed.code(&tech, Method::POST, "/jobs", Some(run(&hidden)))
            .await
            .0,
        404
    );

    // A group in use stays, and nothing leads back to itself.
    let mut entry = run(&mine);
    entry["schedule"] = json!({ "kind": "daily", "time": "02:00" });
    entry["time_zone"] = json!("Europe/Berlin");
    let entry = bed.ok(Method::POST, "/scheduled-tasks", Some(entry)).await;
    assert_eq!(
        (&entry["target_name"], &entry["target"]["kind"]),
        (&json!("Mine"), &json!("group"))
    );
    let first = bed
        .new_group(group("First", scope(&bed.company.id), names(&mine)))
        .await;
    let second = bed
        .new_group(group("Second", scope(&bed.company.id), names(&first)))
        .await;
    assert_eq!(
        (&first["devices"], &second["devices"]),
        (&json!(1), &json!(1))
    );
    assert_eq!(
        second["names"],
        json!([{ "id": first["id"], "name": "First" }])
    );
    let uri = format!("/groups/{}", id(&first));
    let body = group("First", scope(&bed.company.id), names(&second));
    assert_eq!(bed.code(admin, Method::PUT, &uri, Some(body)).await.0, 422);
    let uri = format!("/groups/{}", id(&mine));
    let (status, problem) = bed.code(&tech, Method::DELETE, &uri, None).await;
    assert_eq!((status, &problem["code"]), (409, &json!("group_in_use")));
    let said = problem["detail"].as_str().unwrap();
    assert!(
        said.contains("scheduled task Tidy") && said.contains("group First"),
        "{said}"
    );
    let used = bed
        .code(&tech, Method::GET, &format!("{uri}/used-by"), None)
        .await
        .1;
    assert_eq!(used["items"].as_array().unwrap().len(), 2);
    let uri = format!("/groups/{}", id(&second));
    assert_eq!(bed.code(&tech, Method::DELETE, &uri, None).await.0, 204);
    assert_eq!(bed.code(&tech, Method::GET, &uri, None).await.0, 404);
}
