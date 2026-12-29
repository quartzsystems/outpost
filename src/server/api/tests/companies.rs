// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Company details: the primary site, logos, searching and sorting.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use axum::http::{Method, StatusCode};
use common::TestApp;
use serde_json::{Value, json};
use sqlx::PgPool;

const PW: &str = "correct horse battery staple";

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn details_site_logo_and_search(pool: PgPool) {
    let app = TestApp::new(pool);
    app.create_user("admin@example.com", PW, model::Role::Admin)
        .await;
    let s = app.login("admin@example.com", PW).await;

    // Create with every detail.
    let res = app
        .send(
            Method::POST,
            "/api/v1/companies",
            Some(json!({
                "name": "Acme",
                "description": "Widgets",
                "primary_site": {
                    "name": "Head office",
                    "address_1": "1 Main St",
                    "city": "Springfield",
                    "region": "IL",
                    "country": "us",
                },
            })),
            &s,
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.json());
    let acme = res.json();
    assert_eq!(acme["description"], "Widgets");
    assert_eq!(acme["primary_site"]["country"], "US");
    assert_eq!(acme["logo_url"], Value::Null);
    assert_eq!(
        (&acme["site_count"], &acme["device_count"]),
        (&json!(1), &json!(0))
    );
    let id = acme["id"].as_str().unwrap().to_owned();
    let short_id = acme["short_id"].as_i64().unwrap();

    // Something it has not, and a bad site.
    let res = app
        .send(
            Method::POST,
            "/api/v1/companies",
            Some(json!({ "name": "Nope", "type_id": null })),
            &s,
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    let res = app
        .send(
            Method::POST,
            "/api/v1/companies",
            Some(json!({ "name": "Nope", "primary_site": { "name": "HQ", "address_1": " " } })),
            &s,
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);

    // By short id; update the site.
    let res = app
        .send(
            Method::GET,
            &format!("/api/v1/companies/{short_id}"),
            None,
            &s,
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json()["id"], id.as_str());
    let res = app
        .send(
            Method::PATCH,
            &format!("/api/v1/companies/{id}"),
            Some(json!({
                "primary_site": { "name": "Head office", "address_1": "2 Main St" },
            })),
            &s,
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json());
    assert_eq!(res.json()["primary_site"]["address_1"], "2 Main St");
    assert_eq!(res.json()["primary_site"]["city"], "");

    // Logo.
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend_from_slice(&[0; 16]);
    let res = app
        .request_bytes(
            Method::PUT,
            &format!("/api/v1/companies/{id}/logo"),
            "image/png",
            png.clone(),
            &[("cookie", &s.cookie), ("x-csrf-token", &s.csrf)],
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    let logo_url = res.json()["logo_url"].as_str().unwrap().to_owned();
    let res = app
        .request(Method::GET, &logo_url, None, &[("cookie", &s.cookie)])
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.body, png);
    let res = app
        .request_bytes(
            Method::PUT,
            &format!("/api/v1/companies/{id}/logo"),
            "image/svg+xml",
            b"<svg/>".to_vec(),
            &[("cookie", &s.cookie), ("x-csrf-token", &s.csrf)],
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);

    // Searching and sorting.
    let res = app
        .send(
            Method::POST,
            "/api/v1/companies",
            Some(json!({ "name": "Globex" })),
            &s,
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED);
    let page = app
        .send(
            Method::GET,
            "/api/v1/companies?sort=sites&order=desc",
            None,
            &s,
        )
        .await
        .json();
    assert_eq!(page["items"][0]["name"], "Acme");
    assert_eq!(page["items"][1]["site_count"], 0);
    let page = app
        .send(Method::GET, "/api/v1/companies?q=glob", None, &s)
        .await
        .json();
    assert_eq!(
        (page["matching"].clone(), page["total"].clone()),
        (json!(1), json!(2))
    );

    // Every change was audited.
    let rows = db::audit::for_resource(&app.pool, "company", id.parse().unwrap())
        .await
        .unwrap();
    let actions: Vec<&str> = rows.iter().map(|r| r.action.as_str()).collect();
    assert_eq!(
        actions,
        ["company.create", "company.update", "company.logo_set",]
    );
}
