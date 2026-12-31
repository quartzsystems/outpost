// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Updates of devices: what they are told and say, and what people see of it.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::time::{Duration, Instant};

use axum::http::Method;
use common::bed::{Bed, Watch, company};
use serde_json::{Value, json};
use sim::{
    Connection, Device, Machine, now_ms,
    updates::{details, report, update},
};
use sqlx::PgPool;
use wire::{
    DeviceUpdate, MissingUpdate, PatchingState, Queue, Record, Records, RunState,
    UpdateClassification, UpdateInstall, UpdatePolicyContent, device_update::State, job_content,
    record, run_state, server_message::Body, update_install,
};

const SOON: Duration = Duration::from_secs(5);

/// With the component's own work.
async fn working(pool: PgPool) -> Bed {
    let bed = Bed::new(pool).await;
    tokio::spawn(bed.app.state.rmm.clone().run());
    bed
}

fn policy(change: impl FnOnce(&mut patching::Settings)) -> Value {
    let mut settings = patching::Settings::new(false);
    settings.automation = true;
    change(&mut settings);
    json!({ "name": "Desktops", "description": "", "kind": "desktop_updates",
            "updates": settings })
}

/// The next update policy, as the device reads it, and its version.
async fn told(c: &mut Connection, device: &Device) -> (u64, UpdatePolicyContent) {
    loop {
        if let Body::UpdatePolicy(p) = c.next_within(SOON).await.unwrap() {
            return (p.version, device.verify_updates(&p).unwrap());
        }
    }
}

/// Waits until the device is told to leave out exactly these. One that has
/// just connected may be told what it knows, and a change may take two steps.
async fn told_without(c: &mut Connection, device: &Device, kbs: &[i32]) {
    let until = Instant::now() + SOON;
    while told(c, device).await.1.excluded != kbs {
        assert!(Instant::now() < until, "not told to leave out {kbs:?}");
    }
}

/// Sends the list if the server wants it; whether it did.
async fn send_report(c: &mut Connection, updates: &[DeviceUpdate]) -> bool {
    let parts = report(updates);
    let sha256 = parts[0].sha256.clone();
    c.send(wire::UpdateReportHash { sha256 }).await.unwrap();
    loop {
        match c.next_within(Duration::from_secs(1)).await {
            Ok(Body::UpdateReportWanted(_)) => break,
            Ok(_) => {}
            Err(_) => return false,
        }
    }
    for part in parts {
        c.send(part).await.unwrap();
    }
    true
}

fn standing(version: u64) -> PatchingState {
    PatchingState {
        available: true,
        policy_version: version,
        automation: true,
        assessed_at: now_ms() / 1000,
        next_install_at: now_ms() / 1000 + 3600,
        ..PatchingState::default()
    }
}

impl Bed {
    /// A policy in the default package's place for the company's site.
    async fn deploy(&self, policy: Value) -> String {
        let id = self.ok(Method::POST, "/policies", Some(policy)).await;
        let id = id["id"].as_str().unwrap().to_owned();
        let package = self.package("Full", [None, Some(&id), None]).await;
        self.assign(&[&self.company.site], Some(&package)).await;
        id
    }

    async fn updates(&self, query: &str) -> Value {
        self.ok(Method::GET, &format!("/updates{query}"), None)
            .await
    }

    async fn windows(&self, n: u32) -> Device {
        Device::enroll(&self.server, &self.token().await, &Machine::windows(n))
            .await
            .unwrap()
    }

    /// Has devices do something about their updates.
    async fn patch(&self, uri: &str, body: Value) -> Value {
        self.ok(Method::POST, uri, Some(body)).await
    }

    async fn orders(&self, device: &Device) -> Vec<Value> {
        let uri = format!("/devices/{}/updates", device.id);
        let summary = self.ok(Method::GET, &uri, None).await;
        summary["orders"].as_array().unwrap().clone()
    }

    async fn stands(&self, id: &str, what: &str, ok: impl Fn(&Value) -> bool) -> Value {
        self.until(id, what, |v| ok(&v["patching"])).await["patching"].clone()
    }
}

fn titles(page: &Value) -> Vec<(&str, &str)> {
    let items = page["items"].as_array().unwrap();
    items
        .iter()
        .map(|i| {
            let title = i["title"].as_str().unwrap();
            (
                title.rsplit_once(' ').unwrap().1,
                i["status"].as_str().unwrap(),
            )
        })
        .collect()
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_device_is_told_its_policy_and_says_how_it_stands(pool: PgPool) {
    let bed = working(pool).await;
    let device = bed.device(1).await;
    let mut c = device.connect_ready().await.unwrap();
    // Without a policy its system is to do as it did.
    let (first, content) = told(&mut c, &device).await;
    assert_eq!(content, UpdatePolicyContent::default());
    let id = bed.deploy(policy(|_| {})).await;
    let (version, content) = told(&mut c, &device).await;
    assert!(version > first);
    let settings: patching::Settings = serde_json::from_str(&content.settings).unwrap();
    assert!(settings.automation);

    let mut watch = Watch::open(&bed.app, &bed.admin).await;
    let updates = [
        update(
            details(1, UpdateClassification::SecurityUpdates),
            State::Installed,
        ),
        update(
            details(2, UpdateClassification::SecurityUpdates),
            State::Needed,
        ),
        update(details(3, UpdateClassification::Updates), State::Needed),
        update(details(4, UpdateClassification::Drivers), State::Needed),
        update(
            details(5, UpdateClassification::Updates),
            State::RestartNeeded,
        ),
    ];
    assert!(send_report(&mut c, &updates).await);
    let since = now_ms() / 1000 - 86_400;
    c.send(PatchingState {
        missing: vec![MissingUpdate {
            id: details(3, UpdateClassification::Updates).update.unwrap().id,
            since,
        }],
        restart_pending_since: since,
        ..standing(version)
    })
    .await
    .unwrap();
    let now = bed
        .stands(&device.id, "assessed", |p| p["missing"] == 1)
        .await;
    assert_eq!(now["available"], true);
    assert_eq!((&now["installed"], &now["pending"]), (&json!(1), &json!(2)));
    assert_eq!(now["compliance"], 25);
    assert_ne!(now["restart_pending_since"], Value::Null);
    let event = watch.next_of("patching").await;
    assert_eq!(event["devices"][0]["device_id"], json!(device.id));

    let all = bed.updates("?sort=kb&order=asc").await;
    assert_eq!(
        titles(&all),
        [
            ("1", "installed"),
            ("2", "pending"),
            ("3", "missing"),
            ("4", "not_deployed"),
            ("5", "pending"),
        ]
    );
    assert_eq!(all["matching"], 5);
    let some = bed
        .updates("?status=pending,missing&classification=updates&sort=kb&order=asc")
        .await;
    assert_eq!(titles(&some), [("3", "missing"), ("5", "pending")]);
    assert_eq!(some["items"][1]["restart_needed"], true);
    let found = bed.updates("?q=KB5000004").await;
    assert_eq!(titles(&found), [("4", "not_deployed")]);
    let grouped = bed.updates("/grouped?status=missing").await;
    assert_eq!(grouped["matching"], 1);
    assert_eq!(grouped["items"][0]["devices"]["missing"], 1);

    let summary = bed
        .ok(
            Method::GET,
            &format!("/devices/{}/updates", device.id),
            None,
        )
        .await;
    assert_eq!(summary["policy"]["id"], json!(id));
    assert_eq!(summary["applied"], true);
    assert_eq!(summary["automation_wanted"], true);
    assert_eq!(summary["updates"]["not_deployed"], 1);
    assert_ne!(summary["next_install_at"], Value::Null);
    assert_eq!(summary["next_restart_at"], Value::Null);

    // Nothing is sent twice; after connecting again it is told its policy.
    assert!(!send_report(&mut c, &updates).await);
    c.close().await;
    let mut c = device.connect_ready().await.unwrap();
    assert_eq!(told(&mut c, &device).await.0, version);
    assert!(!send_report(&mut c, &updates).await);

    // Assessing only: neither pending nor missing.
    let changed = policy(|s| s.rules[2].mode = patching::Mode::AssessmentOnly);
    bed.ok(Method::PUT, &format!("/policies/{id}"), Some(changed))
        .await;
    assert!(told(&mut c, &device).await.0 > version);
    bed.stands(&device.id, "without missing ones", |p| p["missing"] == 0)
        .await;

    for query in ["?status=late", "?limit=0", "?classification=x"] {
        let uri = format!("/api/v1/rmm/updates{query}");
        assert_eq!(bed.app.get_as(&uri, &bed.admin).await.0, 400, "{query}");
    }
}

/// The package has a policy for desktops only.
#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_desktop_that_becomes_a_server_gives_its_policy_up(pool: PgPool) {
    let bed = working(pool).await;
    let device = bed.device(1).await;
    bed.deploy(policy(|_| {})).await;
    let mut c = device.connect_ready().await.unwrap();
    // One that has just connected may be told what was before.
    while told(&mut c, &device).await.1.settings.is_empty() {}
    for device_type in [wire::DeviceType::Server, wire::DeviceType::Desktop] {
        c.send(wire::Facts {
            host_name: "sim-00001".into(),
            os_family: wire::OsFamily::Linux.into(),
            os_name: "Simulated Linux".into(),
            os_version: "1".into(),
            arch: "x86_64".into(),
            device_type: device_type.into(),
            is_virtual: true,
            last_user: String::new(),
            last_restart: 0,
        })
        .await
        .unwrap();
        // What it was told at first may come a second time before this.
        let gives_up = device_type == wire::DeviceType::Server;
        while told(&mut c, &device).await.1.settings.is_empty() != gives_up {}
    }
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn installs_are_stored_once_and_progress_is_told_to_who_watches(pool: PgPool) {
    let bed = working(pool).await;
    let device = bed.device(1).await;
    bed.deploy(policy(|_| {})).await;
    let mut c = device.connect_ready().await.unwrap();
    let (version, _) = told(&mut c, &device).await;
    let needed = details(2, UpdateClassification::Updates);
    assert!(send_report(&mut c, &[update(needed.clone(), State::Needed)]).await);
    bed.stands(&device.id, "assessed", |p| p["pending"] == 1)
        .await;

    let mut watch = Watch::open(&bed.app, &bed.admin).await;
    let uri = format!("/api/v1/rmm/devices/{}/watch", device.id);
    let body = Some(json!({ "fast": false, "replay": false }));
    let res = bed.app.send(Method::POST, &uri, body, &bed.admin).await;
    assert!(res.status.is_success(), "{}", res.json());
    c.send(PatchingState {
        progress: Some(wire::UpdateProgress {
            kind: wire::update_progress::Kind::Installing.into(),
            title: needed.title.clone(),
            done: 0,
            total: 1,
        }),
        ..standing(version)
    })
    .await
    .unwrap();
    let event = watch.next_of("update_progress").await;
    assert_eq!(event["progress"]["kind"], "installing");
    let uri = format!("/devices/{}/updates", device.id);
    let summary = bed.ok(Method::GET, &uri, None).await;
    assert_eq!(summary["progress"]["title"], json!(needed.title));

    let install = |id: &str, result: update_install::Result, code| UpdateInstall {
        id: id.into(),
        details: Some(needed.clone()),
        started_at_ms: now_ms() - 1000,
        finished_at_ms: now_ms(),
        result: result.into(),
        error_code: code,
        error: if code == 0 { "" } else { "It broke." }.into(),
        ..UpdateInstall::default()
    };
    let failed = install(
        "0190a0a0-0000-7000-8000-000000000001",
        update_install::Result::Failed,
        -2_145_124_329,
    );
    let done = install(
        "0190a0a0-0000-7000-8000-000000000002",
        update_install::Result::Succeeded,
        0,
    );
    // Sent again, as after a lost answer.
    for (sequence, i) in [(1, &failed), (1, &failed), (2, &done), (2, &done)] {
        c.send(Records {
            queue: Queue::Installs.into(),
            queue_id: 9,
            records: vec![Record {
                sequence,
                body: Some(record::Body::UpdateInstall(i.clone())),
            }],
        })
        .await
        .unwrap();
        loop {
            if let Body::Acknowledge(a) = c.next_within(SOON).await.unwrap() {
                assert_eq!((a.queue(), a.sequence), (Queue::Installs, sequence));
                break;
            }
        }
        let row = bed.updates("").await["items"][0].clone();
        if sequence == 1 {
            assert_eq!(row["status"], "pending");
            assert_eq!(row["error_code"], -2_145_124_329);
            assert_eq!(row["error"], "It broke.");
        } else {
            assert_eq!(row["status"], "installed");
            assert_eq!(row["installed_by"], "policy");
            assert_eq!(row["failed_at"], Value::Null);
        }
    }
    let stored: i64 = sqlx::query_scalar("select count(*) from rmm_update_installs")
        .fetch_one(&bed.app.pool)
        .await
        .unwrap();
    assert_eq!(stored, 2);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn updates_are_seen_in_ones_own_companies_only(pool: PgPool) {
    let bed = working(pool).await;
    let device = bed.device(1).await;
    bed.deploy(policy(|_| {})).await;
    let mut c = device.connect_ready().await.unwrap();
    let needed = update(details(2, UpdateClassification::Updates), State::Needed);
    assert!(send_report(&mut c, &[needed]).await);
    bed.stands(&device.id, "assessed", |p| p["pending"] == 1)
        .await;

    let other = company(&bed.app, &bed.admin, "Other").await;
    let user = bed
        .limited("bo@example.com", model::Role::Technician, &[&other.id])
        .await;
    for uri in ["/updates", "/updates/grouped"] {
        let uri = format!("/api/v1/rmm{uri}");
        let (status, page) = bed.app.get_as(&uri, &user).await;
        assert_eq!((status.as_u16(), &page["matching"]), (200, &json!(0)));
        for place in [
            format!("company_id={}", bed.company.id),
            format!("device_id={}", device.id),
        ] {
            let (status, _) = bed.app.get_as(&format!("{uri}?{place}"), &user).await;
            assert_eq!(status, 404, "{place}");
        }
    }
    let uri = format!("/api/v1/rmm/devices/{}/updates", device.id);
    assert_eq!(bed.app.get_as(&uri, &user).await.0, 404);

    // Archived, it counts nowhere.
    let uri = format!("/devices/{}/archive", device.id);
    bed.ok(Method::POST, &uri, None).await;
    for _ in 0..100 {
        if bed.updates("/grouped").await["matching"] == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("an archived device still counts");
}

fn exclusion(kbs: Value, everywhere: bool, assignments: Value) -> Value {
    json!({ "name": "Printers", "note": "They stop printing.", "kbs": kbs,
            "everywhere": everywhere, "assignments": assignments })
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn an_exclusion_reaches_its_devices_at_once(pool: PgPool) {
    let bed = working(pool).await;
    let device = bed.device(1).await;
    bed.deploy(policy(|_| {})).await;
    let mut c = device.connect_ready().await.unwrap();
    assert!(told(&mut c, &device).await.1.excluded.is_empty());
    let updates = [2, 3].map(|n| update(details(n, UpdateClassification::Updates), State::Needed));
    assert!(send_report(&mut c, &updates).await);
    bed.stands(&device.id, "assessed", |p| p["pending"] == 2)
        .await;

    // Assigned to a group the device then joins.
    let group = json!({ "name": "Printing", "description": "", "scope": { "kind": "all" },
                        "rules": null });
    let group = bed.ok(Method::POST, "/groups", Some(group)).await["id"].clone();
    let body = exclusion(
        json!(["KB5000002", " 5000002 "]),
        false,
        json!([{ "kind": "group", "id": group }]),
    );
    let made = bed
        .ok(Method::POST, "/exclusions", Some(body.clone()))
        .await;
    assert_eq!(made["kbs"], json!([5_000_002]));
    assert_eq!(made["assignments"][0]["name"], "Printing");
    let uri = format!("/groups/{}/devices", group.as_str().unwrap());
    let ids = json!({ "device_ids": [device.id] });
    let uri_full = format!("/api/v1/rmm{uri}");
    let res = bed
        .app
        .send(Method::POST, &uri_full, Some(ids), &bed.admin)
        .await;
    assert_eq!(res.status, 204);
    told_without(&mut c, &device, &[5_000_002]).await;
    bed.stands(&device.id, "excluded", |p| p["pending"] == 1)
        .await;
    let page = bed.updates("?status=excluded").await;
    assert_eq!(titles(&page), [("2", "excluded")]);
    assert_eq!(page["items"][0]["excluded_by"], json!(["Printers"]));
    let used = bed
        .ok(
            Method::GET,
            &format!("/groups/{}/used-by", group.as_str().unwrap()),
            None,
        )
        .await;
    assert_eq!(used["items"][0]["kind"], "exclusion");

    // Another number, for all; then none.
    let id = made["id"].as_str().unwrap();
    let all = exclusion(json!(["5000003"]), true, json!([]));
    bed.ok(Method::PUT, &format!("/exclusions/{id}"), Some(all))
        .await;
    told_without(&mut c, &device, &[5_000_003]).await;
    let gone = json!({ "ids": [id] });
    let res = bed
        .app
        .send(
            Method::POST,
            "/api/v1/rmm/exclusions/delete",
            Some(gone),
            &bed.admin,
        )
        .await;
    assert_eq!(res.status, 204);
    told_without(&mut c, &device, &[]).await;
    let actions: Vec<String> = bed
        .actions()
        .await
        .into_iter()
        .filter(|a| a.starts_with("update_exclusion."))
        .collect();
    assert_eq!(
        actions,
        [
            "update_exclusion.create",
            "update_exclusion.update",
            "update_exclusion.delete"
        ]
    );

    // A group by how up to date devices are would go round for ever.
    let rules = json!({ "format": 1, "match": "all", "groups": [],
        "conditions": [{ "field": "update_compliance", "op": "below", "value": 90 }] });
    let group = json!({ "name": "Behind", "description": "", "scope": { "kind": "all" },
                        "rules": rules });
    let group = bed.ok(Method::POST, "/groups", Some(group)).await["id"].clone();
    let body = exclusion(
        json!(["5000002"]),
        false,
        json!([{ "kind": "group", "id": group }]),
    );
    let res = bed
        .app
        .send(
            Method::POST,
            "/api/v1/rmm/exclusions",
            Some(body),
            &bed.admin,
        )
        .await;
    assert_eq!(res.status, 422, "{}", res.json());
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn an_exclusion_is_changed_with_access_to_all_it_is_assigned_to(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let other = company(&bed.app, &bed.admin, "Other").await;
    let user = bed
        .limited(
            "bo@example.com",
            model::Role::Technician,
            &[&bed.company.id],
        )
        .await;
    let mine = json!({ "kind": "company", "id": bed.company.id });
    let theirs = json!({ "kind": "site", "id": other.site });
    let send = async |method: Method, uri: &str, body: Value| {
        let uri = format!("/api/v1/rmm/exclusions{uri}");
        let res = bed.app.send(method, &uri, Some(body), &user).await;
        res.status.as_u16()
    };
    let kbs = json!(["5000002"]);
    // To nothing, to one's own company; not to all, nor to what one cannot see.
    for (everywhere, assignments, status) in [
        (false, json!([]), 201),
        (false, json!([mine]), 201),
        (true, json!([]), 403),
        (false, json!([mine, theirs]), 422),
    ] {
        let body = exclusion(kbs.clone(), everywhere, assignments);
        assert_eq!(send(Method::POST, "", body.clone()).await, status, "{body}");
    }
    let nonsense = exclusion(json!(["KB12"]), false, json!([]));
    assert_eq!(send(Method::POST, "", nonsense).await, 422);

    let made = async |assignments: Value| {
        let body = exclusion(kbs.clone(), false, assignments);
        let made = bed.ok(Method::POST, "/exclusions", Some(body)).await;
        made["id"].as_str().unwrap().to_owned()
    };
    let shared = made(json!([mine, theirs])).await;
    let hidden = made(json!([theirs])).await;
    let (_, list) = bed.app.get_as("/api/v1/rmm/exclusions", &user).await;
    let items = list["items"].as_array().unwrap();
    assert_eq!(items.len(), 3);
    let seen = items.iter().find(|i| i["id"] == json!(shared)).unwrap();
    assert_eq!(seen["hidden_assignments"], 1);
    assert_eq!(seen["can_manage"], false);
    assert_eq!(seen["assignments"].as_array().unwrap().len(), 1);
    let body = exclusion(kbs, false, json!([mine]));
    let put = |id: &str| format!("/{id}");
    assert_eq!(send(Method::PUT, &put(&shared), body.clone()).await, 403);
    assert_eq!(send(Method::PUT, &put(&hidden), body).await, 404);
    // All of them, or none.
    let own = items.iter().find(|i| i["can_manage"] == true).unwrap();
    let ids = json!({ "ids": [own["id"], shared] });
    assert_eq!(send(Method::POST, "/delete", ids).await, 403);
    let ids = json!({ "ids": [own["id"]] });
    assert_eq!(send(Method::POST, "/delete", ids).await, 204);
    let (_, list) = bed.app.get_as("/api/v1/rmm/exclusions", &user).await;
    assert_eq!(list["items"].as_array().unwrap().len(), 2);
}

/// Sends one record and waits until the server has it.
async fn send_record(c: &mut Connection, queue: Queue, sequence: u64, body: record::Body) {
    let records = Records {
        queue: queue.into(),
        queue_id: 9,
        records: vec![Record {
            sequence,
            body: Some(body),
        }],
    };
    c.send(records).await.unwrap();
    loop {
        if let Body::Acknowledge(a) = c.next_within(SOON).await.unwrap()
            && (a.queue(), a.sequence) == (queue, sequence)
        {
            return;
        }
    }
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn people_have_devices_assess_install_and_restart(pool: PgPool) {
    use job_content::Kind;

    let bed = working(pool).await;
    let (pc, away, other) = (
        bed.windows(1).await,
        bed.windows(2).await,
        bed.device(3).await,
    );
    let mut c = pc.connect_ready().await.unwrap();
    let all = [&pc.id, &away.id, &other.id];
    let asked = json!({ "action": "assess", "device_ids": all });
    let preview = bed.patch("/patching/jobs/preview", asked.clone()).await;
    assert_eq!(preview["runs"], 2);
    assert_eq!(preview["offline"], 1);
    assert_eq!(preview["skipped"], 1);
    assert_eq!(preview["skipped_devices"][0]["device_id"], json!(other.id));
    assert_eq!(bed.patch("/patching/jobs", asked).await, preview);
    let job = c.next_job(&pc, SOON).await.unwrap();
    assert_eq!(job.content.kind(), Kind::Assess);
    let orders = bed.orders(&away).await;
    assert_eq!(orders[0]["status"], "queued");
    assert_eq!(orders[0]["kind"], "assess");
    assert_ne!(orders[0]["started_by"], Value::Null);
    assert_eq!(bed.orders(&other).await[0]["status"], "skipped");
    // Not among the tasks people ran.
    assert_eq!(bed.ok(Method::GET, "/jobs", None).await["matching"], 0);

    // The one that is away is not to do it after all.
    let uri = format!(
        "/api/v1/rmm/patching/runs/{}/cancel",
        orders[0]["id"].as_str().unwrap()
    );
    let res = bed.app.send(Method::POST, &uri, None, &bed.admin).await;
    assert_eq!(res.status, 204);
    assert_eq!(bed.orders(&away).await[0]["status"], "cancelled");

    // Chosen updates: those that are needed by now, and who had them installed.
    let needed = details(2, UpdateClassification::Drivers);
    let has = details(1, UpdateClassification::Updates);
    let list = [
        update(has, State::Installed),
        update(needed.clone(), State::Needed),
    ];
    assert!(send_report(&mut c, &list).await);
    let until = Instant::now() + SOON;
    let page = loop {
        let page = bed.updates("?sort=kb&order=asc").await;
        // The rows are read apart from how many there are.
        if page["items"].as_array().is_some_and(|i| i.len() == 2) {
            break page;
        }
        assert!(Instant::now() < until, "the list is not there: {page}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let ids: Vec<Value> = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| json!({ "device_id": pc.id, "update_id": i["id"] }))
        .collect();
    let has_it = json!({ "updates": [ids[0]] });
    let uri = "/api/v1/rmm/updates/install";
    let res = bed
        .app
        .send(Method::POST, uri, Some(has_it), &bed.admin)
        .await;
    assert_eq!(
        (res.status, &res.json()["code"]),
        (422.try_into().unwrap(), &json!("not_needed"))
    );
    let done = bed
        .patch("/updates/install", json!({ "updates": ids }))
        .await;
    assert_eq!(done["runs"], 1);
    let job = c.next_job(&pc, SOON).await.unwrap();
    assert_eq!(job.content.kind(), Kind::Install);
    assert_eq!(job.content.updates, [needed.update.clone().unwrap()]);
    let result = UpdateInstall {
        id: "0190a0a0-0000-7000-8000-000000000001".into(),
        run_id: job.run_id.clone(),
        details: Some(needed),
        started_at_ms: now_ms() - 1000,
        finished_at_ms: now_ms(),
        result: update_install::Result::Succeeded.into(),
        ..UpdateInstall::default()
    };
    send_record(
        &mut c,
        Queue::Installs,
        1,
        record::Body::UpdateInstall(result),
    )
    .await;
    for (sequence, kind) in [
        run_state::Kind::Held,
        run_state::Kind::Started,
        run_state::Kind::Succeeded,
    ]
    .into_iter()
    .enumerate()
    {
        let state = RunState {
            run_id: job.run_id.clone(),
            kind: kind.into(),
            at_ms: now_ms(),
            ..RunState::default()
        };
        let sequence = u64::try_from(sequence).unwrap() + 1;
        send_record(&mut c, Queue::Runs, sequence, record::Body::RunState(state)).await;
    }
    let orders = bed.orders(&pc).await;
    assert_eq!(
        (&orders[0]["kind"], &orders[0]["updates"]),
        (&json!("install"), &json!(1))
    );
    assert_eq!(orders[0]["status"], "succeeded");
    let page = bed.updates("?classification=drivers").await;
    assert_eq!(page["items"][0]["installed_by"], "manual");
    assert_eq!(page["items"][0]["installer"], orders[0]["started_by"]);
    let history = async |query: &str| {
        let uri = format!("/update-history{query}");
        bed.ok(Method::GET, &uri, None).await
    };
    let row =
        history("?q=KB5000002&result=succeeded&installed_by=manual").await["items"][0].clone();
    assert_eq!(row["installer"], orders[0]["started_by"]);
    assert_eq!(row["company"]["id"], json!(bed.company.id));
    for query in [
        "?installed_by=policy",
        "?result=failed",
        "?classification=updates",
        "?from=2999-01-01T00:00:00Z",
        "?to=2000-01-01T00:00:00Z",
    ] {
        assert_eq!(history(query).await["matching"], 0, "{query}");
    }

    let restart = json!({ "action": "restart", "device_ids": [pc.id], "delay_seconds": 600 });
    bed.patch("/patching/jobs", restart).await;
    let job = c.next_job(&pc, SOON).await.unwrap();
    assert_eq!(job.content.kind(), Kind::Restart);
    assert_eq!(job.content.delay_seconds, 600);

    let actions = bed.actions().await;
    for action in [
        "patching.assess",
        "patching.cancel",
        "patching.install",
        "device.restart",
    ] {
        assert_eq!(
            actions.iter().filter(|a| *a == action).count(),
            1,
            "{action}"
        );
    }
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn only_who_may_has_devices_patched(pool: PgPool) {
    let bed = working(pool).await;
    let (pc, linux) = (bed.windows(1).await, bed.device(2).await);
    let elsewhere = company(&bed.app, &bed.admin, "Elsewhere").await;
    let stranger = bed
        .limited("s@example.com", model::Role::Technician, &[&elsewhere.id])
        .await;
    let reader = bed
        .limited("r@example.com", model::Role::ReadOnly, &[&bed.company.id])
        .await;
    let post = async |s: &_, uri: &str, body: Value| {
        let uri = format!("/api/v1/rmm{uri}");
        bed.app
            .send(Method::POST, &uri, Some(body), s)
            .await
            .status
            .as_u16()
    };
    for action in ["assess", "install_all", "restart"] {
        let body = json!({ "action": action, "device_ids": [pc.id] });
        for uri in ["/patching/jobs", "/patching/jobs/preview"] {
            assert_eq!(post(&stranger, uri, body.clone()).await, 404, "{action}");
            assert_eq!(post(&reader, uri, body.clone()).await, 403, "{action}");
        }
        let body = json!({ "action": action, "device_ids": [linux.id] });
        assert_eq!(post(&bed.admin, "/patching/jobs", body).await, 422);
    }
    let one = json!({ "updates": [{ "device_id": pc.id, "update_id": pc.id }] });
    assert_eq!(post(&stranger, "/updates/install", one.clone()).await, 404);
    assert_eq!(post(&reader, "/updates/install", one).await, 403);
    bed.patch(
        "/patching/jobs",
        json!({ "action": "restart", "device_ids": [pc.id] }),
    )
    .await;
    let run = bed.orders(&pc).await[0]["id"].as_str().unwrap().to_owned();
    let uri = format!("/patching/runs/{run}/cancel");
    assert_eq!(post(&stranger, &uri, json!({})).await, 404);
    assert_eq!(post(&reader, &uri, json!({})).await, 403);
    for body in [
        json!({ "action": "assess", "device_ids": [] }),
        json!({ "action": "assess", "device_ids": [pc.id], "delay_seconds": 5 }),
        json!({ "action": "restart", "device_ids": [pc.id], "delay_seconds": 3601 }),
        json!({ "action": "restart", "device_ids": [pc.id], "wait_seconds": 1 }),
    ] {
        assert_eq!(post(&bed.admin, "/patching/jobs", body).await, 422);
    }
}
