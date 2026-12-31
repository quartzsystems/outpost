// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A served app that simulated agents can connect to.

use std::time::Duration;

use axum::http::{Method, StatusCode};
use futures_util::StreamExt;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sim::{Device, Machine};
use sqlx::PgPool;

use super::{Session, TestApp};

pub const PW: &str = "correct horse battery staple";
pub const SITE_URL: &str = "https://outpost.example.com";

/// What a package's request says.
pub fn package(name: &str, [endpoint, desktop, server]: [Option<&str>; 3]) -> Value {
    json!({
        "name": name, "description": "", "endpoint_policy_id": endpoint,
        "desktop_policy_id": desktop, "server_policy_id": server,
        "communicator_policy_id": null,
    })
}

/// A served app with an administrator, the site URL and one company.
pub struct Bed {
    pub app: TestApp,
    pub server: String,
    pub admin: Session,
    pub company: Company,
}

pub struct Company {
    pub id: String,
    pub site: String,
}

pub async fn company(app: &TestApp, s: &Session, name: &str) -> Company {
    let res = app
        .send(
            Method::POST,
            "/api/v1/companies",
            Some(json!({ "name": name })),
            s,
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.json());
    let id = res.json()["id"].as_str().unwrap().to_owned();
    let site = site(app, s, &id, "Head office").await;
    Company { id, site }
}

pub async fn site(app: &TestApp, s: &Session, company: &str, name: &str) -> String {
    let res = app
        .send(
            Method::POST,
            &format!("/api/v1/companies/{company}/sites"),
            Some(json!({ "name": name, "address_1": "1 Main St" })),
            s,
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.json());
    res.json()["id"].as_str().unwrap().to_owned()
}

impl Bed {
    pub async fn new(pool: PgPool) -> Self {
        Self::with(TestApp::new(pool)).await
    }

    pub async fn with(app: TestApp) -> Self {
        app.create_user("admin@example.com", PW, model::Role::Admin)
            .await;
        let admin = app.login("admin@example.com", PW).await;
        app.set_site_url(SITE_URL, &admin).await;
        let company = company(&app, &admin, "Acme").await;
        Self {
            server: app.serve().await,
            app,
            admin,
            company,
        }
    }

    pub async fn token_with(&self, company: &Company, options: Value) -> (String, String) {
        let mut body = json!({ "company_id": company.id, "site_id": company.site });
        body.as_object_mut()
            .unwrap()
            .extend(options.as_object().unwrap().clone());
        let res = self
            .app
            .send(
                Method::POST,
                "/api/v1/rmm/enrollment-tokens",
                Some(body),
                &self.admin,
            )
            .await;
        assert_eq!(res.status, StatusCode::CREATED, "{}", res.json());
        let created = res.json();
        let secret = created["installers"][0]["download_url"]
            .as_str()
            .unwrap()
            .split_once("?token=")
            .unwrap()
            .1
            .to_owned();
        (created["token"]["id"].as_str().unwrap().to_owned(), secret)
    }

    pub async fn token(&self) -> String {
        self.token_with(&self.company, json!({})).await.1
    }

    pub async fn device(&self, n: u32) -> Device {
        Device::enroll(&self.server, &self.token().await, &Machine::number(n))
            .await
            .unwrap()
    }

    pub async fn view(&self, id: &str) -> Value {
        let (status, view) = self
            .app
            .get_as(&format!("/api/v1/rmm/devices/{id}"), &self.admin)
            .await;
        assert_eq!(status, StatusCode::OK, "{view}");
        view
    }

    /// Waits until the device's view is as `ok` wants it.
    pub async fn until(&self, id: &str, what: &str, ok: impl Fn(&Value) -> bool) -> Value {
        for _ in 0..200 {
            let view = self.view(id).await;
            if ok(&view) {
                return view;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("not {what} within 5 seconds: {}", self.view(id).await);
    }

    pub async fn actions(&self) -> Vec<String> {
        sqlx::query_scalar("select action from audit_log order by at, id")
            .fetch_all(&self.app.pool)
            .await
            .unwrap()
    }
}

impl Bed {
    /// A user limited to these companies, signed in.
    pub async fn limited(&self, email: &str, role: model::Role, companies: &[&str]) -> Session {
        let user = self.app.create_user(email, PW, role).await;
        let res = self
            .app
            .send(
                Method::PATCH,
                &format!("/api/v1/users/{}", user.id),
                Some(json!({ "all_companies": false, "company_ids": companies })),
                &self.admin,
            )
            .await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.json());
        self.app.login(email, PW).await
    }

    /// Creates a package of an Endpoint, a Desktop Updates and a Server
    /// Updates policy.
    pub async fn package(&self, name: &str, policies: [Option<&str>; 3]) -> String {
        let body = package(name, policies);
        let created = self.ok(Method::POST, "/packages", Some(body)).await;
        created["id"].as_str().unwrap().to_owned()
    }

    pub async fn assign(&self, sites: &[&str], package: Option<&str>) {
        let body = json!({ "site_ids": sites, "package_id": package });
        self.ok(Method::PUT, "/site-packages", Some(body)).await;
    }

    /// Sends a request that must succeed; its answer.
    pub async fn ok(&self, method: Method, uri: &str, body: Option<Value>) -> Value {
        let uri = format!("/api/v1/rmm{uri}");
        let res = self.app.send(method.clone(), &uri, body, &self.admin).await;
        assert!(res.status.is_success(), "{method} {uri}: {}", res.json());
        res.json()
    }
}

/// Reads the event stream as the web app does.
pub struct Watch(axum::body::BodyDataStream);

impl Watch {
    pub async fn open(app: &TestApp, s: &Session) -> Self {
        use tower::ServiceExt;
        let req = axum::http::Request::get("/api/v1/rmm/events")
            .header("cookie", &s.cookie)
            .body(axum::body::Body::empty())
            .unwrap();
        let res = app.router.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.headers()["content-type"], "text/event-stream");
        assert_eq!(res.headers()["x-accel-buffering"], "no");
        let mut watch =
            Self(axum::body::Body::new(res.into_body().boxed_unsync()).into_data_stream());
        assert_eq!(watch.next().await.unwrap()["type"], "reset");
        watch
    }

    pub async fn next(&mut self) -> Option<Value> {
        let part = tokio::time::timeout(Duration::from_secs(5), self.0.next())
            .await
            .expect("an event within 5 seconds")?
            .unwrap();
        let text = String::from_utf8(part.to_vec()).unwrap();
        Some(serde_json::from_str(text.trim().strip_prefix("data: ").unwrap()).unwrap())
    }

    /// The next event of this type.
    pub async fn next_of(&mut self, kind: &str) -> Value {
        loop {
            let event = self.next().await.expect("the stream goes on");
            if event["type"] == kind {
                return event;
            }
        }
    }
}
