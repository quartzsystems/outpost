// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The RMM and remote desktop components' status routes.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use axum::http::{Method, StatusCode};
use common::TestApp;
use serde_json::json;
use sqlx::PgPool;

const PW: &str = "correct horse battery staple";

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn each_component_answers_administrators_only(pool: PgPool) {
    let app = TestApp::new(pool);
    app.create_user("admin@example.com", PW, model::Role::Admin)
        .await;
    app.create_user("tech@example.com", PW, model::Role::Technician)
        .await;
    let admin = app.login("admin@example.com", PW).await;
    let tech = app.login("tech@example.com", PW).await;

    for component in ["rmm", "remote"] {
        let uri = format!("/api/v1/{component}/status");
        let res = app.send(Method::GET, &uri, None, &admin).await;
        assert_eq!(res.status, StatusCode::OK, "{uri}");
        assert_eq!(
            res.json(),
            json!({ "component": component, "status": "ok" })
        );

        // The Technician role has no part of administration.
        let res = app.send(Method::GET, &uri, None, &tech).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{uri}");
        assert_eq!(res.content_type(), "application/problem+json");
        assert_eq!(res.json()["code"], "forbidden");

        let res = app.request(Method::GET, &uri, None, &[]).await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED, "{uri}");
        assert_eq!(res.content_type(), "application/problem+json");
    }
}

#[test]
fn both_routes_are_in_the_openapi_document() {
    let doc = serde_json::to_value(api::openapi()).unwrap();
    for component in ["rmm", "remote"] {
        let get = &doc["paths"][format!("/api/v1/{component}/status")]["get"];
        assert_eq!(get["operationId"], format!("{component}Status"));
    }
}
