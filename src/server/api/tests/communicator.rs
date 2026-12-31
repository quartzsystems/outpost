// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Communicator policies: from the page to what a device is told to show.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::{
    TestResponse,
    bed::{Bed, PW, package},
};
use serde_json::{Value, json};
use signing::Role;
use sqlx::PgPool;

const SOON: Duration = Duration::from_secs(5);
const SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8">
    <rect width="8" height="8" fill="#123456"/></svg>"##;

fn policy(name: &str) -> Value {
    json!({
        "name": name, "description": "", "kind": "communicator",
        "tray": {
            "show": true, "name": "{company} Help", "about": true, "contact": true,
            "contact_text": "Call 100", "session_status": false,
            "links": [{ "label": "Portal", "url": "https://help.example.com" }],
        },
        "sessions": {
            "ask": "signed_in", "wait_seconds": 45, "unanswered": "allow", "message": "Hello",
            "notify_start": true, "show_who": false, "banner": true, "may_end": true,
            "notify_end": false,
        },
    })
}

impl Bed {
    async fn code(&self, method: Method, uri: &str, body: Option<Value>) -> (u16, Value) {
        let uri = format!("/api/v1/rmm{uri}");
        let res = self.app.send(method, &uri, body, &self.admin).await;
        (res.status.as_u16(), res.json())
    }

    async fn upload(&self, id: &str, file: &[u8]) -> TestResponse {
        let headers = [
            ("cookie", &*self.admin.cookie),
            ("x-csrf-token", &self.admin.csrf),
        ];
        let uri = format!("/api/v1/rmm/policies/{id}/icon");
        self.app
            .request_bytes(Method::PUT, &uri, "image/png", file.to_vec(), &headers)
            .await
    }

    /// A package with this Communicator policy alone.
    async fn with_communicator(&self, policy: &str) -> String {
        let mut body = package("Shown", [None; 3]);
        body["communicator_policy_id"] = policy.into();
        let made = self.ok(Method::POST, "/packages", Some(body)).await;
        assert_eq!(made["communicator_policy"]["id"], policy);
        made["id"].as_str().unwrap().to_owned()
    }
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_device_is_told_what_to_show_and_when_that_changes(pool: PgPool) {
    let bed = Bed::new(pool).await;
    tokio::spawn(bed.app.state.rmm.clone().run());
    let device = bed.device(1).await;
    let mut c = device.connect(Role::Rmm).await.unwrap();
    // Without a policy: nothing, and it is told so.
    let shown = c.shows(SOON, |_| true).await.unwrap();
    assert_eq!(shown, wire::Communicator::default());

    let made = bed
        .ok(Method::POST, "/policies", Some(policy("Front desks")))
        .await;
    assert_eq!(made["sessions"]["wait_seconds"], 45);
    let id = made["id"].as_str().unwrap();
    let full = bed.with_communicator(id).await;
    bed.assign(&[&bed.company.site], Some(&full)).await;
    let shown = c.shows(SOON, |s| s.tray).await.unwrap();
    assert_eq!(shown.name, "Acme Help");
    assert_eq!(shown.contact, "Call 100");
    assert_eq!(shown.links[0].url, "https://help.example.com");
    assert_eq!((&*shown.company, &*shown.site), ("Acme", "Head office"));
    assert!(shown.about && !shown.session_status && shown.icon.is_empty());
    let view = bed.view(&device.id).await;
    assert_eq!(view["policy"]["communicator"]["name"], "Front desks");

    // Its icon, its settings, and the names in it.
    let res = bed.upload(id, SVG).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json());
    let url = res.json()["icon_url"].as_str().unwrap().to_owned();
    let shown = c.shows(SOON, |s| !s.icon.is_empty()).await.unwrap();
    let cookie = [("cookie", &*bed.admin.cookie)];
    let icon = bed.app.request(Method::GET, &url, None, &cookie).await;
    assert_eq!(icon.status, StatusCode::OK);
    assert_eq!(icon.headers["content-type"], "image/png");
    assert_eq!(icon.body, shown.icon);
    let mut body = policy("Front desks");
    body["tray"]["contact"] = false.into();
    let uri = format!("/policies/{id}");
    bed.ok(Method::PUT, &uri, Some(body)).await;
    let shown = c.shows(SOON, |s| s.contact.is_empty()).await.unwrap();
    assert!(!shown.icon.is_empty());
    let company = format!("/api/v1/companies/{}", bed.company.id);
    let named = Some(json!({ "name": "Apex" }));
    let res = bed
        .app
        .send(Method::PATCH, &company, named, &bed.admin)
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json());
    c.shows(SOON, |s| s.name == "Apex Help").await.unwrap();

    // It says why it cannot show it.
    for problem in ["This desktop has no tray.", ""] {
        c.send(wire::CommunicatorState {
            tray_problem: problem.into(),
        })
        .await
        .unwrap();
        bed.until(&device.id, "why it has none", |v| {
            v["policy"]["tray_problem"] == problem
        })
        .await;
    }

    // One that connects is told at once; one that loses its package shows
    // nothing any more.
    let mut again = device.connect(Role::Rmm).await.unwrap();
    again.shows(SOON, |s| s.name == "Apex Help").await.unwrap();
    bed.assign(&[&bed.company.site], None).await;
    let gone = again.shows(SOON, |s| s.version == 0).await.unwrap();
    assert_eq!(gone, wire::Communicator::default());
    let actions = bed.actions().await;
    assert!(actions.contains(&"policy.icon_set".to_owned()));
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn what_makes_no_sense_or_is_not_allowed_is_refused(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let post = |body| bed.code(Method::POST, "/policies", Some(body));
    for (part, field, value) in [
        ("tray", "name", json!("")),
        (
            "tray",
            "links",
            json!([{ "label": "A", "url": "http://a" }]),
        ),
        ("tray", "contact_text", json!("x".repeat(501))),
        ("sessions", "wait_seconds", json!(5)),
        ("sessions", "message", json!("x".repeat(201))),
        ("sessions", "ask", json!("sometimes")),
    ] {
        let mut body = policy("Wrong");
        body[part][field] = value;
        assert_eq!(post(body).await.0, 422, "{field}");
    }

    let made = bed.ok(Method::POST, "/policies", Some(policy("C"))).await;
    let id = made["id"].as_str().unwrap();
    for (file, status) in [
        (vec![0; 256 * 1024 + 1], 413),
        (b"GIF89a".to_vec(), 422),
        (Vec::new(), 422),
    ] {
        assert_eq!(bed.upload(id, &file).await.status.as_u16(), status);
    }
    let default = bed.ok(Method::GET, "/policies", None).await["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["is_default"] == true)
        .unwrap()["id"]
        .clone();
    let default = default.as_str().unwrap();
    assert_eq!(bed.upload(default, SVG).await.status.as_u16(), 422);
    let mut body = package("P", [None; 3]);
    body["communicator_policy_id"] = default.into();
    assert_eq!(bed.code(Method::POST, "/packages", Some(body)).await.0, 422);
    let full = bed.with_communicator(id).await;
    let uri = format!("/policies/{id}");
    let (status, problem) = bed.code(Method::DELETE, &uri, None).await;
    assert_eq!((status, &problem["code"]), (409, &json!("policy_in_use")));
    let before = bed.actions().await.len();
    // Outpost's own already: nothing to do, and nothing to record.
    let icon = format!("{uri}/icon");
    bed.ok(Method::DELETE, &icon, None).await;
    assert_eq!(bed.actions().await.len(), before);
    bed.ok(Method::DELETE, &format!("/packages/{full}"), None)
        .await;

    bed.app
        .create_user("ed@example.com", PW, model::Role::Technician)
        .await;
    let ed = bed.app.login("ed@example.com", PW).await;
    let api = format!("/api/v1/rmm{icon}");
    let res = bed.app.send(Method::DELETE, &api, None, &ed).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
}
