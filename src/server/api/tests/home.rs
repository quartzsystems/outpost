// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! An organization's home page: Quick Notes, locations and the activity
//! feed.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use axum::http::{Method, StatusCode};
use common::{Session, TestApp};
use serde_json::{Value, json};
use sqlx::PgPool;

const PW: &str = "correct horse battery staple";

async fn user(app: &TestApp, admin: &Session, email: &str, role: &str) -> Session {
    let res = app
        .send(
            Method::POST,
            "/api/v1/users",
            Some(json!({ "email": email, "first_name": "Eve", "role": role, "password": PW })),
            admin,
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.json());
    app.first_login(email, PW).await
}

async fn create(app: &TestApp, s: &Session, uri: &str, body: Value) -> Value {
    let res = app.send(Method::POST, uri, Some(body), s).await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.json());
    res.json()
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn home_shows_notes_locations_and_changes(pool: PgPool) {
    let app = TestApp::new(pool);
    app.create_named_user("root@example.com", PW, model::Role::Admin, "Ada", "Root")
        .await;
    let admin = app.login("root@example.com", PW).await;
    let org = create(
        &app,
        &admin,
        "/api/v1/organizations",
        json!({ "name": "Acme",
                "primary_location": { "name": "HQ", "address_1": "1 Main St" } }),
    )
    .await;
    let id = org["id"].as_str().unwrap().to_owned();
    let base = format!("/api/v1/organizations/{id}");

    let (status, home) = app.get_as(&format!("{base}/home"), &admin).await;
    assert_eq!(status, StatusCode::OK, "{home}");
    assert_eq!(home["quick_notes"], "");
    assert_eq!(home["can_edit_quick_notes"], true);
    let locations = home["locations"].as_array().unwrap();
    assert_eq!(locations.len(), 1);
    assert_eq!(locations[0]["name"], "HQ");

    // Quick Notes: Markdown, kept as written, recorded once per change.
    let notes = "## CSM\nJosie\n\n- VIP";
    let res = app
        .send(
            Method::PUT,
            &format!("{base}/quick-notes"),
            Some(json!({ "quick_notes": notes })),
            &admin,
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json());
    let res = app
        .send(
            Method::PUT,
            &format!("{base}/quick-notes"),
            Some(json!({ "quick_notes": notes })),
            &admin,
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    let res = app
        .send(
            Method::PUT,
            &format!("{base}/quick-notes"),
            Some(json!({ "quick_notes": "x".repeat(20_001) })),
            &admin,
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    let (_, home) = app.get_as(&format!("{base}/home"), &admin).await;
    assert_eq!(home["quick_notes"], notes);

    let (status, feed) = app.get_as(&format!("{base}/activity"), &admin).await;
    assert_eq!(status, StatusCode::OK, "{feed}");
    let actions: Vec<&str> = feed
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["action"].as_str().unwrap())
        .collect();
    assert_eq!(
        actions,
        ["organization.quick_notes_update", "organization.create",]
    );
    assert_eq!(feed[0]["actor_name"], "Ada Root");

    // A reader sees all of it, and cannot change the Quick Notes.
    let reader = user(&app, &admin, "ro@example.com", "read_only").await;
    let (status, home) = app.get_as(&format!("{base}/home"), &reader).await;
    assert_eq!(status, StatusCode::OK, "{home}");
    assert_eq!(home["quick_notes"], notes);
    assert_eq!(home["can_edit_quick_notes"], false);
    let (_, feed) = app.get_as(&format!("{base}/activity"), &reader).await;
    assert_eq!(feed.as_array().unwrap().len(), 2);
    let res = app
        .send(
            Method::PUT,
            &format!("{base}/quick-notes"),
            Some(json!({ "quick_notes": "mine" })),
            &reader,
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    let (status, _) = app
        .get_as(&format!("{base}/activity?limit=0"), &admin)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}
