// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Policies: what they hold, which one a device gets, how it reaches the
//! agents, and who may change them.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::bed::{Bed, company, site};
use serde_json::{Value, json};
use signing::Role;
use sim::{Connection, Device, Machine};
use sqlx::PgPool;
use wire::server_message::Body;

const SOON: Duration = Duration::from_secs(5);

fn policy(name: &str) -> Value {
    json!({
        "name": name,
        "description": "",
        "monitoring": { "email": true, "checks": [] },
        "remote_access": true,
        "patching": false, "scripts": true, "terminal": true,
    })
}

fn cpu(id: &str, percent: u32) -> Value {
    json!({
        "id": id, "name": "Busy", "severity": "warning", "enabled": true,
        "kind": "cpu", "percent": percent, "minutes": 10,
    })
}

const CHECK: &str = "0190a0a0-0000-7000-8000-000000000001";

async fn next_policy(c: &mut Connection) -> wire::Policy {
    match c.next_within(SOON).await.unwrap() {
        Body::Policy(p) => p,
        other => panic!("not a policy: {other:?}"),
    }
}

impl Bed {
    async fn new_policy(&self, body: Value) -> String {
        let created = self.ok(Method::POST, "/policies", Some(body)).await;
        created["id"].as_str().unwrap().to_owned()
    }

    async fn assign(&self, target: &str, policy: Option<&str>) {
        let uri = format!("/{target}/policy");
        self.ok(Method::PUT, &uri, Some(json!({ "policy_id": policy })))
            .await;
    }

    async fn code(&self, method: Method, uri: &str, body: Option<Value>) -> (u16, Value) {
        let uri = format!("/api/v1/rmm{uri}");
        let res = self.app.send(method, &uri, body, &self.admin).await;
        (res.status.as_u16(), res.json())
    }
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn the_default_policy_is_there_and_stays(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let list = bed.ok(Method::GET, "/policies", None).await;
    let items = list["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    let default = &items[0];
    assert_eq!(default["name"], "Default");
    assert_eq!(default["is_default"], true);
    assert_eq!(default["is_built_in"], true);
    assert_eq!(default["remote_access"], true);
    assert_eq!(default["patching"], false);
    let checks = default["monitoring"]["checks"].as_array().unwrap();
    let kinds: Vec<_> = checks
        .iter()
        .map(|c| (c["kind"].as_str().unwrap(), c["severity"].as_str().unwrap()))
        .collect();
    assert_eq!(
        kinds,
        [
            ("cpu", "warning"),
            ("memory", "warning"),
            ("disk", "critical"),
            ("disk", "critical"),
            ("offline", "critical"),
        ]
    );

    let uri = format!("/policies/{}", default["short_id"]);
    assert_eq!(bed.ok(Method::GET, &uri, None).await["id"], default["id"]);
    let (status, problem) = bed.code(Method::DELETE, &uri, None).await;
    assert_eq!((status, &problem["code"]), (409, &json!("policy_built_in")));

    // Another becomes the default: that one cannot go now, and this one
    // still cannot either.
    let other = bed.new_policy(policy("Quiet")).await;
    bed.ok(Method::POST, &format!("/policies/{other}/default"), None)
        .await;
    let (status, problem) = bed
        .code(Method::DELETE, &format!("/policies/{other}"), None)
        .await;
    assert_eq!(
        (status, &problem["code"]),
        (409, &json!("policy_is_default"))
    );
    assert_eq!(bed.ok(Method::GET, &uri, None).await["is_default"], false);
    assert_eq!(bed.code(Method::DELETE, &uri, None).await.0, 409);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn policies_are_created_edited_and_deleted_with_an_audit_row_each(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let mut body = policy("Servers");
    body["monitoring"]["checks"] = json!([
        cpu(CHECK, 80),
        {
            "id": "0190a0a0-0000-7000-8000-000000000002", "name": "Data",
            "severity": "critical", "enabled": false, "kind": "disk",
            "free": 20, "unit": "gigabytes", "volumes": "named", "names": ["D:", "/srv"],
        },
        {
            "id": "0190a0a0-0000-7000-8000-000000000003", "name": "Spooler",
            "severity": "warning", "enabled": true, "kind": "service",
            "windows": "Spooler", "linux": null,
        },
        {
            "id": "0190a0a0-0000-7000-8000-000000000004", "name": "Gone",
            "severity": "critical", "enabled": true, "kind": "offline",
            "minutes": 10, "devices": "desktops",
        },
    ]);
    let id = bed.new_policy(body.clone()).await;
    let uri = format!("/policies/{id}");
    let saved = bed.ok(Method::GET, &uri, None).await;
    for part in [
        "name",
        "monitoring",
        "remote_access",
        "patching",
        "scripts",
        "terminal",
    ] {
        assert_eq!(saved[part], body[part], "{part}");
    }

    // Saving what is there changes nothing, not even the version.
    let same = bed.ok(Method::PUT, &uri, Some(body.clone())).await;
    assert_eq!(same["version"], saved["version"]);
    body["patching"] = json!(true);
    let changed = bed.ok(Method::PUT, &uri, Some(body.clone())).await;
    assert_ne!(changed["version"], saved["version"]);

    let (status, problem) = bed
        .code(Method::POST, "/policies", Some(policy("servers")))
        .await;
    assert_eq!((status, &problem["code"]), (409, &json!("name_taken")));
    for wrong in [
        json!([cpu(CHECK, 0)]),
        json!([cpu(CHECK, 101)]),
        json!([cpu(CHECK, 50), cpu(CHECK, 60)]),
        json!([{ "id": CHECK, "name": "x", "severity": "warning", "enabled": true,
                 "kind": "service", "windows": null, "linux": null }]),
        json!([{ "id": CHECK, "name": "x", "severity": "warning", "enabled": true,
                 "kind": "ping" }]),
    ] {
        let mut body = policy("Wrong");
        body["monitoring"]["checks"] = wrong.clone();
        let (status, _) = bed.code(Method::POST, "/policies", Some(body)).await;
        assert!((400..500).contains(&status), "{status} for {wrong}");
    }

    // One in use stays, and says where it is used.
    let target = format!("sites/{}", bed.company.site);
    bed.assign(&target, Some(&id)).await;
    let (status, problem) = bed.code(Method::DELETE, &uri, None).await;
    assert_eq!((status, &problem["code"]), (409, &json!("policy_in_use")));
    let detail = problem["detail"].as_str().unwrap();
    assert!(
        detail.contains("0 companies, 1 site and 0 devices"),
        "{detail}"
    );
    bed.assign(&target, None).await;
    // Again changes nothing and is not noted.
    bed.assign(&target, None).await;
    bed.ok(Method::DELETE, &uri, None).await;
    assert_eq!(bed.code(Method::GET, &uri, None).await.0, 404);
    // Its name is free again.
    bed.new_policy(policy("Servers")).await;

    let noted: Vec<String> = bed
        .actions()
        .await
        .into_iter()
        .filter(|a| a.starts_with("policy."))
        .collect();
    assert_eq!(
        noted,
        [
            "policy.create",
            "policy.update",
            "policy.assign",
            "policy.assign",
            "policy.delete",
            "policy.create"
        ]
    );
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn the_nearest_policy_applies_and_reaches_the_agents(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let device = bed.device(1).await;
    let dev = format!("devices/{}", device.id);
    let mut rmm = device.connect(Role::Rmm).await.unwrap();
    let mut remote = device.connect(Role::Remote).await.unwrap();
    // The Offline check is the server's own.
    assert_eq!(rmm.policy.checks.len(), 4);
    assert!(remote.policy.remote_access);

    let mut ids = Vec::new();
    for name in ["Of company", "Of site", "Of device"] {
        ids.push(bed.new_policy(policy(name)).await);
    }
    let targets = [
        (format!("companies/{}", bed.company.id), "company"),
        (format!("sites/{}", bed.company.site), "site"),
        (dev.clone(), "device"),
    ];
    for (id, (target, source)) in ids.iter().zip(&targets) {
        bed.assign(target, Some(id)).await;
        let sent = next_policy(&mut rmm).await;
        assert_eq!(sent.id, *id);
        assert_eq!(next_policy(&mut remote).await.version, sent.version);

        // The device page shows it, and what the agents say they run.
        rmm.send(wire::PolicyApplied {
            version: sent.version,
            remote_access: false,
        })
        .await
        .unwrap();
        remote
            .send(wire::PolicyApplied {
                version: sent.version,
                remote_access: true,
            })
            .await
            .unwrap();
        let view = bed
            .until(&device.id, "running it", |v| {
                v["policy"]["rmm_version"] == json!(sent.version)
                    && v["policy"]["remote_version"] == json!(sent.version)
            })
            .await;
        assert_eq!(view["policy"]["id"], id.as_str());
        assert_eq!(view["policy"]["source"], *source);
        assert_eq!(view["policy"]["version"], json!(sent.version));
        assert_eq!(view["policy"]["remote_access"], true);
    }

    let of_company = format!("/companies/{}/policies", bed.company.id);
    let shown = bed.ok(Method::GET, &of_company, None).await;
    assert_eq!(shown["company"]["name"], "Of company");
    assert_eq!(shown["company"]["source"], "company");
    assert_eq!(shown["sites"][0]["policy"]["name"], "Of site");
    assert_eq!(shown["sites"][0]["policy"]["source"], "site");
    let list = bed
        .ok(
            Method::GET,
            &format!("/policies/{}/assignments", ids[2]),
            None,
        )
        .await;
    assert_eq!(list["items"][0]["target"], "device");
    assert_eq!(list["items"][0]["name"], "sim-00001");

    // An edit reaches it too; one of a policy further away does not.
    let mut edited = policy("Of company");
    edited["patching"] = json!(true);
    bed.ok(Method::PUT, &format!("/policies/{}", ids[0]), Some(edited))
        .await;
    let mut edited = policy("Of device");
    edited["monitoring"]["checks"] = json!([cpu(CHECK, 80)]);
    edited["remote_access"] = json!(false);
    bed.ok(Method::PUT, &format!("/policies/{}", ids[2]), Some(edited))
        .await;
    let sent = next_policy(&mut rmm).await;
    assert_eq!(sent.id, ids[2]);
    assert_eq!(sent.checks[0].id, CHECK);
    assert!(!next_policy(&mut remote).await.remote_access);

    // Cleared, it falls back in order.
    for (target, id) in [
        (&targets[2].0, Some(&ids[1])),
        (&targets[1].0, Some(&ids[0])),
        (&targets[0].0, None),
    ] {
        bed.assign(target, None).await;
        let sent = next_policy(&mut rmm).await;
        match id {
            Some(id) => assert_eq!(sent.id, *id),
            None => assert_eq!(sent.checks.len(), 4),
        }
    }
    assert_eq!(bed.view(&device.id).await["policy"]["source"], "default");

    // So does another default, and another site.
    bed.ok(Method::POST, &format!("/policies/{}/default", ids[0]), None)
        .await;
    assert_eq!(next_policy(&mut rmm).await.id, ids[0]);
    let branch = site(&bed.app, &bed.admin, &bed.company.id, "Branch").await;
    bed.assign(&format!("sites/{branch}"), Some(&ids[1])).await;
    bed.ok(
        Method::PATCH,
        &format!("/{dev}"),
        Some(json!({ "site_id": branch })),
    )
    .await;
    assert_eq!(next_policy(&mut rmm).await.id, ids[1]);

    // One that was away gets it on connecting.
    rmm.close().await;
    bed.assign(&dev, Some(&ids[2])).await;
    let rmm = device.connect(Role::Rmm).await.unwrap();
    assert_eq!(rmm.policy.id, ids[2]);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn many_devices_are_assigned_at_once_or_none(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let (a, b) = (bed.device(1).await, bed.device(2).await);
    let id = bed.new_policy(policy("Many")).await;
    let body = |ids: &[&str]| Some(json!({ "device_ids": ids, "policy_id": id }));
    bed.ok(Method::POST, "/devices/policy", body(&[&a.id, &b.id]))
        .await;
    for d in [&a, &b] {
        assert_eq!(bed.view(&d.id).await["policy"]["source"], "device");
    }
    bed.ok(
        Method::POST,
        "/devices/policy",
        Some(json!({ "device_ids": [a.id, b.id], "policy_id": null })),
    )
    .await;
    assert_eq!(bed.view(&b.id).await["policy"]["source"], "default");

    bed.ok(Method::POST, &format!("/devices/{}/archive", b.id), None)
        .await;
    let refused = body(&[&a.id, &b.id]);
    assert_eq!(
        bed.code(Method::POST, "/devices/policy", refused).await.0,
        409
    );
    let refused = body(&[&a.id, CHECK]);
    assert_eq!(
        bed.code(Method::POST, "/devices/policy", refused).await.0,
        404
    );
    assert_eq!(
        bed.code(Method::POST, "/devices/policy", body(&[])).await.0,
        422
    );
    assert_eq!(bed.view(&a.id).await["policy"]["source"], "default");
    let none = Some(json!({ "policy_id": CHECK }));
    let uri = format!("/devices/{}/policy", a.id);
    assert_eq!(bed.code(Method::PUT, &uri, none).await.0, 422);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn policies_need_policies_manage_and_stay_within_companies(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let globex = company(&bed.app, &bed.admin, "Globex").await;
    let (_, token) = bed.token_with(&globex, json!({})).await;
    let mine = bed.device(1).await;
    let theirs = Device::enroll(&bed.server, &token, &Machine::number(2))
        .await
        .unwrap();
    let id = bed.new_policy(policy("Shared")).await;
    bed.assign(&format!("companies/{}", bed.company.id), Some(&id))
        .await;
    bed.assign(&format!("companies/{}", globex.id), Some(&id))
        .await;

    let only = [bed.company.id.as_str()];
    let reader = bed
        .limited("reader@example.com", model::Role::ReadOnly, &only)
        .await;
    let manager = bed
        .limited("manager@example.com", model::Role::Manager, &only)
        .await;

    // Both see the policies, and their use in what they can access.
    let one = format!("/api/v1/rmm/policies/{id}");
    for s in [&reader, &manager] {
        let (status, seen) = bed.app.get_as(&one, s).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(seen["usage"]["companies"], 1);
        let (_, list) = bed.app.get_as(&format!("{one}/assignments"), s).await;
        assert_eq!(list["items"].as_array().unwrap().len(), 1);
        assert_eq!(list["items"][0]["name"], "Acme");
        let uri = format!("/api/v1/rmm/companies/{}/policies", globex.id);
        assert_eq!(bed.app.get_as(&uri, s).await.0, StatusCode::NOT_FOUND);
    }

    // A policy is the whole instance's: a manager of one company assigns it
    // there and does not change it.
    let all = bed
        .app
        .create_user("all@example.com", common::bed::PW, model::Role::Manager)
        .await;
    assert!(all.all_companies);
    let all = bed.app.login("all@example.com", common::bed::PW).await;
    let requests = [
        (
            Method::POST,
            "/api/v1/rmm/policies".to_owned(),
            Some(policy("New")),
        ),
        (Method::PUT, one.clone(), Some(policy("Renamed"))),
        (Method::POST, format!("{one}/default"), None),
    ];
    for (method, uri, body) in &requests {
        for (s, status) in [
            (&reader, StatusCode::FORBIDDEN),
            (&manager, StatusCode::FORBIDDEN),
        ] {
            let res = bed.app.send(method.clone(), uri, body.clone(), s).await;
            assert_eq!(res.status, status, "{uri}");
        }
        let res = bed.app.send(method.clone(), uri, body.clone(), &all).await;
        assert!(res.status.is_success(), "{uri}: {}", res.json());
    }
    let res = bed.app.send(Method::DELETE, &one, None, &manager).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    let body = Some(json!({ "policy_id": id }));
    let of = |company: &str, site: &str, device: &str| {
        [
            format!("/api/v1/rmm/companies/{company}/policy"),
            format!("/api/v1/rmm/sites/{site}/policy"),
            format!("/api/v1/rmm/devices/{device}/policy"),
        ]
    };
    for uri in of(&bed.company.id, &bed.company.site, &mine.id) {
        for (s, status) in [
            (&reader, StatusCode::FORBIDDEN),
            (&manager, StatusCode::NO_CONTENT),
        ] {
            let res = bed.app.send(Method::PUT, &uri, body.clone(), s).await;
            assert_eq!(res.status, status, "{uri}");
        }
    }
    for uri in of(&globex.id, &globex.site, &theirs.id) {
        for s in [&reader, &manager] {
            let res = bed.app.send(Method::PUT, &uri, body.clone(), s).await;
            assert_eq!(res.status, StatusCode::NOT_FOUND, "{uri}");
        }
    }
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_wrong_clock_shows_on_the_device(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let mut device = bed.device(1).await;
    assert_eq!(bed.view(&device.id).await["clock_offset"], Value::Null);
    device.clock_ms = Some(sim::now_ms() + 3_600_000);
    let _connection = device.connect(Role::Rmm).await.unwrap();
    let ahead = bed.view(&device.id).await["clock_offset"].as_i64().unwrap();
    assert!((3590..=3601).contains(&ahead), "{ahead}");
}
