// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use axum::http::{Method, StatusCode};
use common::{Session, TestApp};
use serde_json::{Value, json};
use sqlx::PgPool;

const PW: &str = "correct horse battery staple";

async fn admin(app: &TestApp) -> Session {
    app.create_user("ada@example.com", PW, model::Role::Admin)
        .await;
    app.login("ada@example.com", PW).await
}

/// Moves every session of the instance `minutes` into the past, as if unused.
async fn idle_for(app: &TestApp, minutes: i32) {
    sqlx::query("update sessions set last_seen_at = now() - make_interval(mins => $1)")
        .bind(minutes)
        .execute(&app.pool)
        .await
        .unwrap();
}

async fn me(app: &TestApp, s: &Session) -> StatusCode {
    app.send(Method::GET, "/api/v1/me", None, s).await.status
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn an_idle_session_ends(pool: PgPool) {
    let app = TestApp::new(pool);
    let s = admin(&app).await;
    // Used 29 minutes ago: still live, and now used again.
    idle_for(&app, 29).await;
    assert_eq!(me(&app, &s).await, StatusCode::OK);
    let recent: bool = sqlx::query_scalar(
        "select bool_and(last_seen_at > now() - interval '1 minute') from sessions",
    )
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert!(recent, "using the session records it");
    // Unused past the default 30 minutes: gone.
    idle_for(&app, 31).await;
    assert_eq!(me(&app, &s).await, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn the_idle_timeout_is_a_setting_and_twelve_hours_still_end_it(pool: PgPool) {
    let app = TestApp::new(pool);
    let s = admin(&app).await;
    let res = app
        .send(Method::GET, "/api/v1/settings/security", None, &s)
        .await;
    assert_eq!(res.json()["idle_timeout_minutes"], 30);
    let mut settings = res.json();
    for bad in [4, 721] {
        settings["idle_timeout_minutes"] = json!(bad);
        let res = app
            .send(
                Method::PUT,
                "/api/v1/settings/security",
                Some(settings.clone()),
                &s,
            )
            .await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    }
    settings["idle_timeout_minutes"] = json!(120);
    let res = app
        .send(Method::PUT, "/api/v1/settings/security", Some(settings), &s)
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json());
    idle_for(&app, 90).await;
    assert_eq!(me(&app, &s).await, StatusCode::OK);

    // Kept alive all along, it still ends 12 hours after signing in.
    sqlx::query("update sessions set expires_at = now() - interval '1 second'")
        .execute(&app.pool)
        .await
        .unwrap();
    assert_eq!(me(&app, &s).await, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn ending_ones_other_sessions(pool: PgPool) {
    let app = TestApp::new(pool);
    let here = admin(&app).await;
    let there = app.login("ada@example.com", PW).await;
    app.create_user("grace@example.com", PW, model::Role::Technician)
        .await;
    let grace = app.login("grace@example.com", PW).await;

    let res = app
        .send(Method::GET, "/api/v1/me/sessions", None, &here)
        .await;
    assert_eq!(res.status, StatusCode::OK);
    let list = res.json();
    let list = list.as_array().unwrap();
    assert_eq!(list.len(), 2, "only Ada's own: {list:?}");
    let current: Vec<&Value> = list.iter().filter(|s| s["current"] == true).collect();
    assert_eq!(current.len(), 1);
    let this_id = current[0]["id"].as_str().unwrap().to_owned();
    let other_id = list.iter().find(|s| s["current"] == false).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Not this one: that is signing out.
    let res = app
        .send(
            Method::DELETE,
            &format!("/api/v1/me/sessions/{this_id}"),
            None,
            &here,
        )
        .await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    // Not someone else's: it does not exist for Ada.
    let grace_id: uuid::Uuid = sqlx::query_scalar(
        "select s.id from sessions s join users u on u.id = s.user_id
         where u.email = 'grace@example.com'",
    )
    .fetch_one(&app.pool)
    .await
    .unwrap();
    let res = app
        .send(
            Method::DELETE,
            &format!("/api/v1/me/sessions/{grace_id}"),
            None,
            &here,
        )
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert_eq!(me(&app, &grace).await, StatusCode::OK);

    let res = app
        .send(
            Method::DELETE,
            &format!("/api/v1/me/sessions/{other_id}"),
            None,
            &here,
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    assert_eq!(me(&app, &there).await, StatusCode::UNAUTHORIZED);
    assert_eq!(me(&app, &here).await, StatusCode::OK);
    let revoked: i64 = sqlx::query_scalar(
        "select count(*) from audit_log where action = 'auth.session_revoked'
         and resource_id = $1",
    )
    .bind(uuid::Uuid::parse_str(&other_id).unwrap())
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert_eq!(revoked, 1);
}
