// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Policies: what they hold, which one a device gets, how it reaches the
//! agents, and who may change them.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::bed::{Bed, company, package, site};
use serde_json::{Value, json};
use signing::Role;
use sim::Connection;
use sqlx::PgPool;
use wire::server_message::Body;

const SOON: Duration = Duration::from_secs(5);

fn policy(name: &str) -> Value {
    json!({
        "name": name,
        "description": "",
        "monitoring": { "email": true, "checks": [] },
        "remote_access": true,
        "kind": "endpoint", "scripts": true, "terminal": true,
    })
}

fn cpu(id: &str, percent: u32) -> Value {
    json!({
        "id": id, "name": "Busy", "severity": "warning", "enabled": true,
        "kind": "cpu", "percent": percent, "minutes": 10,
    })
}

fn updates(name: &str, kind: &str) -> Value {
    let settings = patching::Settings::new(kind == "server_updates");
    json!({ "name": name, "description": "", "kind": kind, "updates": settings })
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
    assert_eq!(default["kind"], "endpoint");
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
        {
            "id": "0190a0a0-0000-7000-8000-000000000005", "name": "Late",
            "severity": "critical", "enabled": true, "kind": "updates_missing", "days": 14,
        },
        {
            "id": "0190a0a0-0000-7000-8000-000000000006", "name": "Restart",
            "severity": "warning", "enabled": true, "kind": "restart_pending", "days": 7,
        },
    ]);
    let id = bed.new_policy(body.clone()).await;
    let uri = format!("/policies/{id}");
    let saved = bed.ok(Method::GET, &uri, None).await;
    for part in [
        "name",
        "monitoring",
        "remote_access",
        "kind",
        "scripts",
        "terminal",
    ] {
        assert_eq!(saved[part], body[part], "{part}");
    }

    // Saving what is there changes nothing, not even the version.
    let same = bed.ok(Method::PUT, &uri, Some(body.clone())).await;
    assert_eq!(same["version"], saved["version"]);
    body["scripts"] = json!(false);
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
    let holder = bed.package("Holder", [Some(&id), None, None]).await;
    let (status, problem) = bed.code(Method::DELETE, &uri, None).await;
    assert_eq!((status, &problem["code"]), (409, &json!("policy_in_use")));
    let detail = problem["detail"].as_str().unwrap();
    assert!(detail.contains("Holder"), "{detail}");
    let shown = bed.ok(Method::GET, &uri, None).await;
    assert_eq!(shown["packages"][0]["name"], "Holder");
    bed.ok(Method::DELETE, &format!("/packages/{holder}"), None)
        .await;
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
            "policy.delete",
            "policy.create"
        ]
    );
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn update_policies_are_of_two_kinds_and_keep_theirs(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let id = bed.new_policy(updates("Both", "desktop_updates")).await;
    // The same name again, for another kind.
    bed.new_policy(updates("Both", "server_updates")).await;
    let uri = format!("/policies/{id}");
    let saved = bed.ok(Method::GET, &uri, None).await;
    assert_eq!(saved["kind"], "desktop_updates");
    assert_eq!(saved["updates"]["automation"], false);
    assert_eq!(
        saved["updates"]["rules"][7]["classification"],
        "feature_updates"
    );

    let mut on = updates("Both", "desktop_updates");
    on["updates"]["automation"] = json!(true);
    let changed = bed.ok(Method::PUT, &uri, Some(on.clone())).await;
    assert_eq!(changed["updates"]["automation"], true);
    assert_ne!(changed["version"], saved["version"]);

    let (status, _) = bed
        .code(Method::PUT, &uri, Some(updates("Both", "server_updates")))
        .await;
    assert_eq!(status, 422);
    let default = format!("{uri}/default");
    assert_eq!(bed.code(Method::POST, &default, None).await.0, 422);
    let mut wrong = on.clone();
    wrong["updates"]["install"]["to"] = wrong["updates"]["install"]["from"].clone();
    assert_eq!(bed.code(Method::PUT, &uri, Some(wrong)).await.0, 422);
    let mut wrong = on.clone();
    wrong["updates"]["rules"].as_array_mut().unwrap().pop();
    assert_eq!(bed.code(Method::PUT, &uri, Some(wrong)).await.0, 422);
    let mut wrong = on;
    wrong["scripts"] = json!(true);
    let (status, _) = bed.code(Method::PUT, &uri, Some(wrong)).await;
    assert!((400..500).contains(&status), "{status}");
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_sites_package_applies_and_reaches_the_agents(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let device = bed.device(1).await;
    let site_id = bed.company.site.clone();
    let mut rmm = device.connect(Role::Rmm).await.unwrap();
    let mut remote = device.connect(Role::Remote).await.unwrap();
    // The Offline check is the server's own.
    assert_eq!(rmm.policy.checks.len(), 4);
    assert!(remote.policy.remote_access);
    let view = bed.view(&device.id).await;
    assert_eq!(view["policy"]["package"]["name"], "Default");
    assert_eq!(view["policy"]["package_is_default"], true);
    assert_eq!(view["policy"]["updates"], Value::Null);

    let first = bed.new_policy(policy("First")).await;
    let second = bed.new_policy(policy("Second")).await;
    let desktops = bed.new_policy(updates("D", "desktop_updates")).await;
    let servers = bed.new_policy(updates("S", "server_updates")).await;
    let full = [
        Some(first.as_str()),
        Some(desktops.as_str()),
        Some(servers.as_str()),
    ];
    let office = bed.package("Office", full).await;
    bed.assign(&[&site_id], Some(&office)).await;
    let sent = next_policy(&mut rmm).await;
    assert_eq!(sent.id, first);
    assert_eq!(next_policy(&mut remote).await.version, sent.version);

    // The device page shows it, and what the agents say they run.
    let applied = |remote_access| wire::PolicyApplied {
        version: sent.version,
        remote_access,
    };
    rmm.send(applied(false)).await.unwrap();
    remote.send(applied(true)).await.unwrap();
    let view = bed
        .until(&device.id, "running it", |v| {
            v["policy"]["rmm_version"] == json!(sent.version)
                && v["policy"]["remote_version"] == json!(sent.version)
        })
        .await;
    assert_eq!(view["policy"]["id"], first.as_str());
    assert_eq!(view["policy"]["version"], json!(sent.version));
    assert_eq!(view["policy"]["remote_access"], true);
    assert_eq!(view["policy"]["package"]["id"], office.as_str());
    assert_eq!(view["policy"]["package_is_default"], false);
    let expected = match view["device_type"].as_str().unwrap() {
        "server" => "S",
        _ => "D",
    };
    assert_eq!(view["policy"]["updates"]["name"], expected);

    // An edit reaches it; one of a policy it does not have does not.
    bed.ok(
        Method::PUT,
        &format!("/policies/{second}"),
        Some(policy("Second one")),
    )
    .await;
    let mut edited = policy("First");
    edited["monitoring"]["checks"] = json!([cpu(CHECK, 80)]);
    edited["remote_access"] = json!(false);
    bed.ok(Method::PUT, &format!("/policies/{first}"), Some(edited))
        .await;
    let sent = next_policy(&mut rmm).await;
    assert_eq!(sent.id, first);
    assert_eq!(sent.checks[0].id, CHECK);
    assert!(!next_policy(&mut remote).await.remote_access);

    // So does another policy in the package, and an empty slot.
    let office_uri = format!("/packages/{office}");
    let of = |policy| Some(package("Office", [policy, None, None]));
    bed.ok(Method::PUT, &office_uri, of(Some(&second))).await;
    assert_eq!(next_policy(&mut rmm).await.id, second);
    bed.ok(Method::PUT, &office_uri, of(None)).await;
    assert_eq!(next_policy(&mut rmm).await.checks.len(), 4);
    assert_eq!(bed.view(&device.id).await["policy"]["updates"], Value::Null);
    // And another default policy, which is what the empty slot means.
    bed.ok(Method::POST, &format!("/policies/{first}/default"), None)
        .await;
    assert_eq!(next_policy(&mut rmm).await.id, first);

    // The site back on the default package, and another default package.
    bed.ok(Method::PUT, &office_uri, of(Some(&second))).await;
    assert_eq!(next_policy(&mut rmm).await.id, second);
    bed.assign(&[&site_id], None).await;
    assert_eq!(next_policy(&mut rmm).await.checks.len(), 4);
    bed.ok(Method::POST, &format!("{office_uri}/default"), None)
        .await;
    assert_eq!(next_policy(&mut rmm).await.id, second);

    // Another site.
    let branch = site(&bed.app, &bed.admin, &bed.company.id, "Branch").await;
    let small = bed.package("Small", [Some(&first), None, None]).await;
    bed.assign(&[&branch], Some(&small)).await;
    let moved = Some(json!({ "site_id": branch }));
    bed.ok(Method::PATCH, &format!("/devices/{}", device.id), moved)
        .await;
    assert_eq!(next_policy(&mut rmm).await.id, first);

    // One that was away gets it on connecting.
    rmm.close().await;
    bed.assign(&[&branch], Some(&office)).await;
    let rmm = device.connect(Role::Rmm).await.unwrap();
    assert_eq!(rmm.policy.id, second);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn packages_are_created_edited_and_deleted_with_an_audit_row_each(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let list = bed.ok(Method::GET, "/packages", None).await;
    let default = list["items"][0].clone();
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert_eq!(default["name"], "Default");
    assert_eq!(default["endpoint_policy"]["name"], "Default");
    assert_eq!(default["desktop_policy"], Value::Null);
    assert_eq!(default["sites"], 1);
    let default = format!("/packages/{}", default["short_id"]);
    let (status, problem) = bed.code(Method::DELETE, &default, None).await;
    assert_eq!(
        (status, &problem["code"]),
        (409, &json!("package_built_in"))
    );

    let servers = bed.new_policy(updates("S", "server_updates")).await;
    // A slot takes its kind only.
    let wrong = Some(package("P", [None, Some(&servers), None]));
    assert_eq!(bed.code(Method::POST, "/packages", wrong).await.0, 422);
    let id = bed.package("P", [None, None, Some(&servers)]).await;
    let taken = Some(package("p", [None; 3]));
    let (status, problem) = bed.code(Method::POST, "/packages", taken).await;
    assert_eq!((status, &problem["code"]), (409, &json!("name_taken")));
    let uri = format!("/packages/{id}");
    // Saving what is there is no change.
    let same = Some(package("P", [None, None, Some(&servers)]));
    bed.ok(Method::PUT, &uri, same).await;
    let saved = bed
        .ok(Method::PUT, &uri, Some(package("Q", [None; 3])))
        .await;
    assert_eq!(saved["server_policy"], Value::Null);

    let branch = site(&bed.app, &bed.admin, &bed.company.id, "Branch").await;
    let both = [bed.company.site.as_str(), branch.as_str()];
    bed.assign(&both, Some(&id)).await;
    bed.assign(&both, Some(&id)).await;
    assert_eq!(bed.ok(Method::GET, &uri, None).await["sites"], 2);
    let (status, problem) = bed.code(Method::DELETE, &uri, None).await;
    assert_eq!((status, &problem["code"]), (409, &json!("package_in_use")));
    let detail = problem["detail"].as_str().unwrap();
    assert!(detail.contains("Branch (Acme)"), "{detail}");
    bed.assign(&[&branch], None).await;
    let of = format!("/site-packages?company_id={}", bed.company.id);
    let sites = bed.ok(Method::GET, &of, None).await;
    let shown: Vec<_> = sites["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["package"]["name"].as_str().unwrap(),
                s["is_default"] == true,
            )
        })
        .collect();
    assert_eq!(shown, [("Q", false), ("Default", true)]);

    // All or none.
    for (sites, package, expected) in [
        (vec![branch.as_str(), CHECK], Some(id.as_str()), 404),
        (vec![branch.as_str()], Some(CHECK), 422),
        (vec![], None, 422),
    ] {
        let body = Some(json!({ "site_ids": sites, "package_id": package }));
        let (status, _) = bed.code(Method::PUT, "/site-packages", body).await;
        assert_eq!(status, expected);
    }
    assert_eq!(bed.ok(Method::GET, &uri, None).await["sites"], 1);

    bed.ok(Method::POST, &format!("{uri}/default"), None).await;
    let (status, problem) = bed.code(Method::DELETE, &uri, None).await;
    assert_eq!(
        (status, &problem["code"]),
        (409, &json!("package_is_default"))
    );
    bed.ok(Method::POST, &format!("{default}/default"), None)
        .await;
    bed.assign(&[&bed.company.site], None).await;
    bed.ok(Method::DELETE, &uri, None).await;
    assert_eq!(bed.code(Method::GET, &uri, None).await.0, 404);

    let noted: Vec<String> = bed
        .actions()
        .await
        .into_iter()
        .filter_map(|a| a.strip_prefix("package.").map(str::to_owned))
        .collect();
    assert_eq!(
        noted,
        [
            "create",
            "update",
            "assign",
            "assign",
            "assign",
            "set_default",
            "set_default",
            "assign",
            "delete"
        ]
    );
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn policies_need_policies_manage_and_stay_within_companies(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let globex = company(&bed.app, &bed.admin, "Globex").await;
    let id = bed.new_policy(policy("Shared")).await;
    let shared = bed.package("Shared", [Some(&id), None, None]).await;
    bed.assign(&[&bed.company.site, &globex.site], Some(&shared))
        .await;

    let only = [bed.company.id.as_str()];
    let reader = bed
        .limited("reader@example.com", model::Role::ReadOnly, &only)
        .await;
    let manager = bed
        .limited("manager@example.com", model::Role::Manager, &only)
        .await;

    // Both see policies and packages, and their use in what they can access.
    let one = format!("/api/v1/rmm/policies/{id}");
    let pack = format!("/api/v1/rmm/packages/{shared}");
    for s in [&reader, &manager] {
        assert_eq!(bed.app.get_as(&one, s).await.0, StatusCode::OK);
        assert_eq!(bed.app.get_as(&pack, s).await.1["sites"], 1);
        let uri = "/api/v1/rmm/site-packages";
        let (_, list) = bed.app.get_as(uri, s).await;
        assert_eq!(list["items"].as_array().unwrap().len(), 1);
        assert_eq!(list["items"][0]["company_name"], "Acme");
        let uri = format!("{uri}?company_id={}", globex.id);
        let (_, list) = bed.app.get_as(&uri, s).await;
        assert_eq!(list["items"], json!([]));
    }

    // They are the whole instance's: a manager of one company assigns a
    // package there and does not change it.
    let all = bed
        .app
        .create_user("all@example.com", common::bed::PW, model::Role::Manager)
        .await;
    assert!(all.all_companies);
    let all = bed.app.login("all@example.com", common::bed::PW).await;
    let post = |uri: &str, body| (Method::POST, uri.to_owned(), body);
    let requests = [
        post("/api/v1/rmm/policies", Some(policy("New"))),
        (Method::PUT, one.clone(), Some(policy("Renamed"))),
        post(&format!("{one}/default"), None),
        post("/api/v1/rmm/packages", Some(package("New", [None; 3]))),
        (
            Method::PUT,
            pack.clone(),
            Some(package("Renamed", [None; 3])),
        ),
        post(&format!("{pack}/default"), None),
    ];
    for (method, uri, body) in &requests {
        for s in [&reader, &manager] {
            let res = bed.app.send(method.clone(), uri, body.clone(), s).await;
            assert_eq!(res.status, StatusCode::FORBIDDEN, "{uri}");
        }
        let res = bed.app.send(method.clone(), uri, body.clone(), &all).await;
        assert!(res.status.is_success(), "{uri}: {}", res.json());
    }
    for uri in [&one, &pack] {
        let res = bed.app.send(Method::DELETE, uri, None, &manager).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN);
    }

    for (site, s, status) in [
        (&bed.company.site, &reader, StatusCode::FORBIDDEN),
        (&bed.company.site, &manager, StatusCode::NO_CONTENT),
        (&globex.site, &reader, StatusCode::NOT_FOUND),
        (&globex.site, &manager, StatusCode::NOT_FOUND),
    ] {
        let body = Some(json!({ "site_ids": [site], "package_id": null }));
        let uri = "/api/v1/rmm/site-packages";
        let res = bed.app.send(Method::PUT, uri, body, s).await;
        assert_eq!(res.status, status);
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
