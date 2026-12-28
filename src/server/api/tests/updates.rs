// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Updates of devices: what they are told and say, and what people see of it.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::time::Duration;

use axum::http::Method;
use common::bed::{Bed, Watch, company};
use serde_json::{Value, json};
use sim::{
    Connection, Device, now_ms,
    updates::{details, report, update},
};
use sqlx::PgPool;
use wire::{
    DeviceUpdate, MissingUpdate, PatchingState, Queue, Record, Records, UpdateClassification,
    UpdateInstall, UpdatePolicyContent, device_update::State, record, server_message::Body,
    update_install,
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
