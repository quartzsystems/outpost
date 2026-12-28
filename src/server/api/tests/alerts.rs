// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Alerts: opened and closed by devices and by the server, and what people
//! may do about them.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::{
    Session,
    bed::{Bed, Watch, company},
    mail::{mail_server, next_mail, set_up},
};
use serde_json::{Value, json};
use signing::Role;
use sim::Connection;
use sqlx::PgPool;
use wire::{
    Acknowledge, AlertEvent, Policy, Queue, Record, Records, alert_event::Kind, check, record,
    server_message::Body,
};

const SOON: Duration = Duration::from_secs(5);

fn now() -> i64 {
    sim::now_ms() / 1000
}

/// An event of the Default policy's check of the system volume.
fn event(policy: &Policy, kind: Kind, subject: &str) -> AlertEvent {
    let check = policy
        .checks
        .iter()
        .find(|c| matches!(c.kind, Some(check::Kind::Disk(_))))
        .unwrap();
    AlertEvent {
        kind: kind.into(),
        at: now(),
        policy_id: policy.id.clone(),
        check_id: check.id.clone(),
        subject: subject.into(),
        name: check.name.clone(),
        severity: check.severity,
        message: format!("{subject} has 3.1 GB free of 237 GB"),
    }
}

/// Sends events numbered from `first` and waits until they are acknowledged.
async fn report(c: &mut Connection, first: u64, events: Vec<AlertEvent>) -> Acknowledge {
    let records = (first..)
        .zip(events)
        .map(|(sequence, e)| Record {
            sequence,
            body: Some(record::Body::Alert(e)),
        })
        .collect();
    c.send(Records {
        queue: Queue::Alerts.into(),
        queue_id: 3,
        records,
    })
    .await
    .unwrap();
    loop {
        if let Body::Acknowledge(a) = c.next_within(SOON).await.unwrap() {
            return a;
        }
    }
}

impl Bed {
    async fn alerts(&self, query: &str) -> Vec<Value> {
        let page = self
            .ok(Method::GET, &format!("/alerts?{query}"), None)
            .await;
        page["items"].as_array().unwrap().clone()
    }

    async fn post(&self, s: &Session, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let uri = format!("/api/v1/rmm{uri}");
        let res = self.app.send(Method::POST, &uri, body, s).await;
        (res.status, res.json())
    }
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_device_opens_and_closes_alerts_once(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let device = bed.device(1).await;
    let mut c = device.connect(Role::Rmm).await.unwrap();
    let policy = c.policy.clone();
    let mut watch = Watch::open(&bed.app, &bed.admin).await;

    let opened = event(&policy, Kind::Opened, "C:");
    let a = report(&mut c, 1, vec![opened.clone()]).await;
    assert_eq!((a.queue(), a.queue_id, a.sequence), (Queue::Alerts, 3, 1));
    // The alert and its device, in either order.
    let (mut live, mut shown) = (Value::Null, Value::Null);
    while live.is_null() || shown.is_null() {
        let event = watch.next().await.unwrap();
        match event["type"].as_str().unwrap() {
            "alert" => live = event["alert"].clone(),
            "updated" => shown = event["device"].clone(),
            _ => {}
        }
    }
    assert_eq!(live["message"], "C: has 3.1 GB free of 237 GB");
    assert_eq!(shown["alerts"], json!({ "open": 1, "worst": "critical" }));

    // Sent again after a lost acknowledgement, with another volume.
    let other = event(&policy, Kind::Opened, "D:");
    let closed = event(&policy, Kind::Closed, "C:");
    report(&mut c, 1, vec![opened, other, closed]).await;
    let open = bed.alerts("").await;
    assert_eq!(open.len(), 1);
    assert_eq!(open[0]["subject"], "D:");
    assert_eq!(open[0]["severity"], "critical");
    assert_eq!(open[0]["device"]["id"], device.id.as_str());
    assert_eq!(open[0]["company"]["name"], "Acme");
    assert_eq!(open[0]["site"]["name"], "Head office");
    let closed = bed.alerts("status=closed").await;
    assert_eq!(closed.len(), 1);
    assert_eq!(closed[0]["close_reason"], "passed");

    // One the device's clock puts in the future, one without sense.
    let mut early = event(&policy, Kind::Opened, "E:");
    early.at = now() + 25;
    let mut broken = event(&policy, Kind::Opened, "F:");
    broken.check_id = "x".into();
    assert_eq!(report(&mut c, 4, vec![early, broken]).await.sequence, 5);
    assert_eq!(bed.alerts("q=E:").await.len(), 1);
    assert!(bed.alerts("q=F:").await.is_empty());
    assert_eq!(
        bed.alerts("sort=message&order=asc").await[0]["subject"],
        "D:"
    );
    assert_eq!(bed.alerts("severity=warning").await.len(), 0);

    // The machines do not get into the audit log.
    assert!(!bed.actions().await.iter().any(|a| a.starts_with("alert.")));
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn people_acknowledge_and_close(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let device = bed.device(1).await;
    let mut c = device.connect(Role::Rmm).await.unwrap();
    let policy = c.policy.clone();
    let events = ["C:", "D:", "E:"].map(|v| event(&policy, Kind::Opened, v));
    report(&mut c, 1, events.to_vec()).await;
    let alerts = bed.alerts("sort=message&order=asc").await;
    let id = |n: usize| alerts[n]["id"].as_str().unwrap();

    let mine = [&*bed.company.id];
    let reader = bed
        .limited("reader@example.com", model::Role::ReadOnly, &mine)
        .await;
    let technician = bed
        .limited("tech@example.com", model::Role::Technician, &mine)
        .await;
    let elsewhere = company(&bed.app, &bed.admin, "Other").await;
    let outsider = bed
        .limited("out@example.com", model::Role::Technician, &[&elsewhere.id])
        .await;

    // Whoever may only look sees them and may do nothing.
    let (status, page) = bed.app.get_as("/api/v1/rmm/alerts", &reader).await;
    assert_eq!((status, &page["total"]), (StatusCode::OK, &json!(3)));
    for deed in ["acknowledge", "close"] {
        let one = format!("/alerts/{}/{deed}", id(0));
        assert_eq!(bed.post(&reader, &one, None).await.0, 403);
        assert_eq!(bed.post(&outsider, &one, None).await.0, 404);
        let many = format!("/alerts/{deed}");
        let ids = json!({ "ids": [id(0), id(1)] });
        assert_eq!(bed.post(&reader, &many, Some(ids.clone())).await.0, 403);
        assert_eq!(bed.post(&outsider, &many, Some(ids)).await.0, 404);
        let none = json!({ "ids": [] });
        assert_eq!(bed.post(&technician, &many, Some(none)).await.0, 422);
        // One that is not there, and nothing happens to the other.
        let ids = json!({ "ids": [id(0), device.id] });
        assert_eq!(bed.post(&technician, &many, Some(ids)).await.0, 404);
    }
    let (_, page) = bed.app.get_as("/api/v1/rmm/alerts", &outsider).await;
    assert_eq!(page["total"], 0);
    let uri = format!("/api/v1/rmm/alerts?company_id={}", bed.company.id);
    assert_eq!(bed.app.get_as(&uri, &outsider).await.0, 404);
    assert_eq!(bed.alerts("").await.len(), 3);

    let mut watch = Watch::open(&bed.app, &reader).await;
    let mut nothing = Watch::open(&bed.app, &outsider).await;
    let one = format!("/alerts/{}/acknowledge", id(0));
    let (status, seen) = bed.post(&technician, &one, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(seen["acknowledged_at"].is_string() && seen["closed_at"].is_null());
    let live = watch.next_of("alert").await;
    assert_eq!(live["alert"]["acknowledged_by"], seen["acknowledged_by"]);
    let ids = json!({ "ids": [id(0), id(1)] });
    let (status, after) = bed
        .post(&technician, "/alerts/acknowledge", Some(ids.clone()))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(after[0]["acknowledged_at"], seen["acknowledged_at"]);
    let (status, after) = bed.post(&technician, "/alerts/close", Some(ids)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(after[1]["close_reason"], "by_hand");
    assert!(after[1]["closed_by"].is_string());
    let actions = bed.actions().await;
    let count = |a: &str| actions.iter().filter(|x| *x == a).count();
    assert_eq!((count("alert.acknowledge"), count("alert.close")), (2, 2));

    // The device finds that it passes, and later that it fails again.
    report(&mut c, 4, vec![event(&policy, Kind::Closed, "C:")]).await;
    let closed = bed.alerts("status=closed&q=C:").await;
    assert_eq!(closed[0]["close_reason"], "by_hand");
    report(&mut c, 5, vec![event(&policy, Kind::Opened, "C:")]).await;
    assert_eq!(bed.alerts("q=C:").await.len(), 1);

    // Nothing of it reached the other company.
    let waited = tokio::time::timeout(Duration::from_millis(200), nothing.next()).await;
    assert!(waited.is_err(), "{waited:?}");
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn alerts_go_with_their_check_and_their_device(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let device = bed.device(1).await;
    let mut c = device.connect(Role::Rmm).await.unwrap();
    let policy = c.policy.clone();
    report(&mut c, 1, vec![event(&policy, Kind::Opened, "C:")]).await;

    let mut watch = Watch::open(&bed.app, &bed.admin).await;
    let quiet = json!({
        "name": "Quiet", "description": "", "remote_access": true, "patching": false, "scripts": true, "terminal": true,
        "monitoring": { "email": true, "checks": [] },
    });
    let quiet = bed.ok(Method::POST, "/policies", Some(quiet)).await;
    let uri = format!("/devices/{}/policy", device.id);
    let assign = |id: Value| Some(json!({ "policy_id": id }));
    bed.ok(Method::PUT, &uri, assign(quiet["id"].clone())).await;
    let live = watch.next_of("alert").await;
    assert_eq!(live["alert"]["close_reason"], "check_removed");

    // Noticed before the device heard of its new policy.
    report(&mut c, 2, vec![event(&policy, Kind::Opened, "D:")]).await;
    assert!(bed.alerts("").await.is_empty());

    bed.ok(Method::PUT, &uri, assign(Value::Null)).await;
    report(&mut c, 3, vec![event(&policy, Kind::Opened, "C:")]).await;
    assert_eq!(bed.alerts("").await.len(), 1);
    let uri = format!("/devices/{}/archive", device.id);
    bed.ok(Method::POST, &uri, None).await;
    assert!(bed.alerts("").await.is_empty());
    let closed = bed.alerts("status=closed&q=C:&sort=closed").await;
    assert_eq!(closed[0]["close_reason"], "device_archived");
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_server_that_is_away_has_an_alert(pool: PgPool) {
    let bed = Bed::new(pool).await;
    // By the numbers the simulation gives them: a server and a desktop.
    let server = bed.device(4).await;
    let desktop = bed.device(5).await;
    let connected = bed.device(8).await;
    for d in [&server, &desktop] {
        d.connect(Role::Rmm).await.unwrap().close().await;
        bed.until(&d.id, "offline", |v| v["agents"]["rmm"]["online"] == false)
            .await;
    }
    let stays = connected.connect(Role::Rmm).await.unwrap();
    let away = |minutes: i32| {
        sqlx::query("update rmm_devices set rmm_last_seen_at = now() - make_interval(mins => $1)")
            .bind(minutes)
            .execute(&bed.app.pool)
    };
    let rmm = &bed.app.state.rmm;
    let long_ago = model::OffsetDateTime::UNIX_EPOCH;
    let look = |since, back| async move { rmm.look_for_offline(since, back).await.unwrap() };
    let pass = Duration::from_secs(120);

    away(4).await.unwrap();
    look(long_ago, pass).await;
    assert!(bed.alerts("").await.is_empty());
    away(6).await.unwrap();
    // This server only just started, and cannot tell.
    look(model::OffsetDateTime::now_utc(), pass).await;
    assert!(bed.alerts("").await.is_empty());
    look(long_ago, pass).await;
    look(long_ago, pass).await;
    let open = bed.alerts("").await;
    assert_eq!(open.len(), 1);
    assert_eq!(open[0]["device"]["id"], server.id.as_str());
    let message = open[0]["message"].as_str().unwrap();
    assert!(message.starts_with("Not connected since 20"), "{message}");

    // Closed by hand it stays closed for as long as the device is away.
    let uri = format!("/alerts/{}/close", open[0]["id"].as_str().unwrap());
    bed.ok(Method::POST, &uri, None).await;
    look(long_ago, pass).await;
    assert!(bed.alerts("").await.is_empty());
    server.connect(Role::Rmm).await.unwrap().close().await;
    bed.until(&server.id, "offline", |v| {
        v["agents"]["rmm"]["online"] == false
    })
    .await;
    sqlx::query("update rmm_alerts set opened_at = opened_at - interval '1 hour'")
        .execute(&bed.app.pool)
        .await
        .unwrap();
    away(6).await.unwrap();
    look(long_ago, pass).await;
    assert_eq!(bed.alerts("").await.len(), 1);

    // Back, but only just; then for long enough.
    let _c = server.connect(Role::Rmm).await.unwrap();
    look(long_ago, pass).await;
    assert_eq!(bed.alerts("").await.len(), 1);
    look(long_ago, Duration::ZERO).await;
    assert!(bed.alerts("").await.is_empty());
    drop(stays);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn what_opened_and_closed_while_away_is_kept(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let device = bed.device(1).await;
    let mut c = device.connect(Role::Rmm).await.unwrap();
    let policy = c.policy.clone();
    // Both happened while nobody was connected: each is kept, in order.
    let mut opened = event(&policy, Kind::Opened, "C:");
    opened.at = now() - 600;
    let mut closed = event(&policy, Kind::Closed, "C:");
    closed.at = now() - 300;
    report(&mut c, 1, vec![opened, closed]).await;
    let alerts = bed.alerts("status=closed").await;
    let at = |field: &str| alerts[0][field].as_str().unwrap().to_owned();
    assert!(at("opened_at") < at("closed_at"));
}

async fn alert_settings(bed: &Bed, recipients: &[&str]) -> Value {
    let body = json!({
        "recipients": recipients, "severities": ["critical"], "history_days": 30,
    });
    bed.ok(Method::PUT, "/alert-settings", Some(body)).await
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn critical_alerts_are_mailed_and_too_many_become_one(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let device = bed.device(1).await;
    let mut c = device.connect(Role::Rmm).await.unwrap();
    let policy = c.policy.clone();
    let mut mailing = rmm::Mailing::new(bed.app.state.rmm.clone());
    let (port, mut inbox) = mail_server().await;

    // Nobody is to hear of it, and nobody hears of it later.
    report(&mut c, 1, vec![event(&policy, Kind::Opened, "A:")]).await;
    set_up(&bed.app, &bed.admin, port).await;
    alert_settings(&bed, &["Ops@Example.com", "boss@example.com"]).await;
    mailing.round().await.unwrap();

    let mut warning = event(&policy, Kind::Opened, "W:");
    warning.severity = wire::Severity::Warning.into();
    let critical = event(&policy, Kind::Opened, "C:");
    report(&mut c, 2, vec![warning, critical]).await;
    mailing.round().await.unwrap();
    let first = next_mail(&mut inbox).await;
    assert!(first.contains("To: ops@example.com"), "{first}");
    assert!(first.contains("Subject: Critical: "), "{first}");
    assert!(first.contains("C: has 3.1 GB free of 237 GB"), "{first}");
    let link = format!("{}/devices/", common::bed::SITE_URL);
    assert!(first.contains(&link), "{first}");
    let second = next_mail(&mut inbox).await;
    assert!(second.contains("To: boss@example.com"), "{second}");
    mailing.round().await.unwrap();
    assert!(inbox.try_recv().is_err(), "sent once");

    // 24 more: 19 of them fit, and the rest come as one once there is room.
    alert_settings(&bed, &["ops@example.com"]).await;
    let many = (0..24).map(|n| event(&policy, Kind::Opened, &format!("/mnt/{n}")));
    report(&mut c, 4, many.collect()).await;
    mailing.round().await.unwrap();
    for _ in 0..19 {
        next_mail(&mut inbox).await;
    }
    mailing.round().await.unwrap();
    assert!(inbox.try_recv().is_err(), "no more than 20");
    sqlx::query("update rmm_alert_emails set sent_at = sent_at - interval '11 minutes'")
        .execute(&bed.app.pool)
        .await
        .unwrap();
    mailing.round().await.unwrap();
    let summary = next_mail(&mut inbox).await;
    assert!(summary.contains("5 more alerts opened"), "{summary}");
    let link = format!("{}/alerts", common::bed::SITE_URL);
    assert!(summary.contains(&link), "{summary}");
    mailing.round().await.unwrap();
    assert!(inbox.try_recv().is_err(), "once");
    // One that closes sends nothing.
    report(&mut c, 30, vec![event(&policy, Kind::Closed, "C:")]).await;
    mailing.round().await.unwrap();
    assert!(inbox.try_recv().is_err());
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn mail_that_fails_is_tried_again_and_a_quiet_policy_sends_none(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let device = bed.device(1).await;
    let mut c = device.connect(Role::Rmm).await.unwrap();
    let policy = c.policy.clone();
    alert_settings(&bed, &["ops@example.com"]).await;
    // Nothing listens there.
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = closed.local_addr().unwrap().port();
    drop(closed);
    set_up(&bed.app, &bed.admin, port).await;
    report(&mut c, 1, vec![event(&policy, Kind::Opened, "C:")]).await;
    let mut mailing = rmm::Mailing::new(bed.app.state.rmm.clone());
    mailing.round().await.unwrap();
    assert_eq!(bed.alerts("").await.len(), 1);

    let (port, mut inbox) = mail_server().await;
    set_up(&bed.app, &bed.admin, port).await;
    // The mail server is left alone for a while.
    mailing.round().await.unwrap();
    assert!(inbox.try_recv().is_err());
    let mut later = rmm::Mailing::new(bed.app.state.rmm.clone());
    later.round().await.unwrap();
    assert!(next_mail(&mut inbox).await.contains("C: has"));

    let uri = format!("/policies/{}", policy.id);
    let mut quiet = bed.ok(Method::GET, &uri, None).await;
    quiet["monitoring"]["email"] = json!(false);
    let quiet = json!({
        "name": quiet["name"], "description": quiet["description"],
        "monitoring": quiet["monitoring"], "remote_access": true, "patching": false, "scripts": true, "terminal": true,
    });
    bed.ok(Method::PUT, &uri, Some(quiet)).await;
    report(&mut c, 2, vec![event(&policy, Kind::Opened, "D:")]).await;
    later.round().await.unwrap();
    assert!(inbox.try_recv().is_err());
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn alert_settings_are_checked_and_audited(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let shown = bed.ok(Method::GET, "/alert-settings", None).await;
    let default = json!({ "recipients": [], "severities": ["critical"], "history_days": 30 });
    assert_eq!(shown, default);
    let saved = alert_settings(&bed, &["Ops@Example.com ", "ops@example.com"]).await;
    assert_eq!(saved["recipients"], json!(["ops@example.com"]));
    alert_settings(&bed, &["ops@example.com"]).await;
    let actions = bed.actions().await;
    let saves = actions.iter().filter(|a| *a == "settings.update").count();
    // The site URL of the test bed is the other.
    assert_eq!(saves, 2, "{actions:?}");

    let uri = "/api/v1/rmm/alert-settings";
    for (recipients, days) in [(json!(["nobody"]), 30), (json!([]), 0)] {
        let body = json!({ "recipients": recipients, "severities": [], "history_days": days });
        let res = bed.app.send(Method::PUT, uri, Some(body), &bed.admin).await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    let manager = bed
        .limited("m@example.com", model::Role::Manager, &[&bed.company.id])
        .await;
    assert_eq!(bed.app.get_as(uri, &manager).await.0, 403);
    let res = bed
        .app
        .send(Method::PUT, uri, Some(default), &manager)
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
}
