// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! HTTP API: routes, handlers, middleware and the OpenAPI document.
//!
//! Every route is registered through `utoipa-axum`, so a route cannot exist
//! without appearing in the OpenAPI document. Routes are either public
//! (health, readiness, login and its second step) or protected; every protected route sits behind
//! [`session::require_session`].

mod hashing;
mod routes;
pub mod session;
mod views;

use std::{sync::Arc, time::Duration};

use axum::{Json, Router, extract::FromRef, middleware, routing::get};
use utoipa::{
    Modify, OpenApi,
    openapi::security::{ApiKey, ApiKeyValue, SecurityScheme},
};
use utoipa_axum::{router::OpenApiRouter, routes};

use http::{
    agents::{Agents, Offer},
    client_ip, error, rate_limit,
};

/// Shared state for every handler.
#[derive(Clone)]
pub struct AppState {
    pub pool: db::PgPool,
    pub login_limiter: Arc<rate_limit::LoginLimiter>,
    /// Password reset e-mails asked for, per address and client.
    pub reset_limiter: Arc<rate_limit::LoginLimiter>,
    /// Slots for argon2id runs; see [`hashing`].
    pub hashing: Arc<tokio::sync::Semaphore>,
    /// Whose `X-Forwarded-For` is believed; see [`http::client_ip`].
    pub trusted_proxies: Arc<client_ip::TrustedProxies>,
    /// The `auth` instance key: seals users' TOTP secrets.
    pub auth_key: Arc<vault::DataKey>,
    /// The devices' connections, shared by the two components.
    pub agents: Agents,
    pub rmm: rmm::Rmm,
    pub remote: remote::Remote,
}

impl AppState {
    pub fn new(pool: db::PgPool, auth_key: vault::DataKey, command_keys: rmm::CommandKeys) -> Self {
        let files = rmm::AgentFiles::default();
        Self::with_agents(pool, auth_key, command_keys, files, Duration::ZERO)
    }

    /// A state with agents to install and to update to, which connected
    /// agents do within `update_spread`.
    pub fn with_agents(
        pool: db::PgPool,
        auth_key: vault::DataKey,
        command_keys: rmm::CommandKeys,
        files: rmm::AgentFiles,
        update_spread: Duration,
    ) -> Self {
        let offer = Offer {
            version: files.version().map(str::to_owned),
            update_spread,
        };
        let agents = Agents::new(pool.clone(), offer);
        let auth_key = Arc::new(auth_key);
        Self {
            rmm: rmm::Rmm::new(
                pool.clone(),
                agents.clone(),
                files,
                auth_key.clone(),
                command_keys,
            ),
            remote: remote::Remote::new(pool.clone(), agents.clone()),
            agents,
            pool,
            login_limiter: Arc::new(rate_limit::LoginLimiter::new(rate_limit::Limits::default())),
            reset_limiter: Arc::new(rate_limit::LoginLimiter::new(rate_limit::Limits::RESETS)),
            hashing: hashing::semaphore(),
            trusted_proxies: Arc::new(client_ip::TrustedProxies::default()),
            auth_key,
        }
    }

    /// Believes `X-Forwarded-For` from these proxies (the default: loopback).
    #[must_use]
    pub fn with_trusted_proxies(mut self, proxies: client_ip::TrustedProxies) -> Self {
        self.trusted_proxies = Arc::new(proxies);
        self
    }
}

#[derive(OpenApi)]
#[openapi(
    info(
        title = "Outpost API",
        description = "Self-hosted RMM platform with built-in remote desktop.",
        license(name = "MIT", identifier = "MIT")
    ),
    modifiers(&SecuritySchemes),
    tags(
        (name = "system", description = "Liveness, readiness and version"),
        (name = "auth", description = "Sessions"),
        (name = "mfa", description = "Your second sign-in factor"),
        (name = "settings", description = "Instance settings"),
        (name = "users", description = "User accounts and profile pictures"),
        (name = "roles", description = "Built-in and custom roles"),
        (name = "groups", description = "Groups of users and their companies"),
        (name = "companies", description = "Client companies"),
        (name = "admin", description = "Instance administration"),
        (name = "rmm", description = "The RMM component"),
        (name = "remote", description = "The remote desktop component"),
    )
)]
struct ApiDoc;

struct SecuritySchemes;

impl Modify for SecuritySchemes {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        let components = openapi.components.get_or_insert_with(Default::default);
        components.add_security_scheme(
            "session",
            SecurityScheme::ApiKey(ApiKey::Cookie(ApiKeyValue::with_description(
                session::SESSION_COOKIE,
                "Session cookie set by POST /api/v1/auth/login.",
            ))),
        );
        components.add_security_scheme(
            "csrf",
            SecurityScheme::ApiKey(ApiKey::Header(ApiKeyValue::with_description(
                "X-CSRF-Token",
                "The session's csrf_token; required on every mutating request.",
            ))),
        );
    }
}

/// Routes that need no session.
fn public() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(routes::health::health))
        .routes(routes!(routes::ready::ready))
        .routes(routes!(routes::auth::login))
        .routes(routes!(routes::mfa::verify))
        .routes(routes!(routes::branding::branding))
        .routes(routes!(routes::password_reset::request))
        .routes(routes!(routes::password_reset::check))
        .routes(routes!(routes::password_reset::complete))
        .routes(routes!(routes::branding::logo))
        .merge(rmm::public_router())
        .merge(remote::public_router())
}

/// Routes that require a session (and CSRF on mutating methods).
fn protected() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(routes::auth::logout))
        .routes(routes!(routes::auth::me))
        .routes(routes!(routes::sessions::list_mine))
        .routes(routes!(routes::sessions::revoke_mine))
        .routes(routes!(routes::mfa::status))
        .routes(routes!(routes::mfa::enroll))
        .routes(routes!(routes::mfa::confirm))
        .routes(routes!(routes::mfa::disable))
        .routes(routes!(routes::mfa::regenerate_recovery_codes))
        .routes(routes!(routes::mfa::reset))
        .routes(routes!(
            routes::settings::security,
            routes::settings::update_security
        ))
        .routes(routes!(routes::settings::password_policy))
        .routes(routes!(
            routes::branding::settings,
            routes::branding::update_settings
        ))
        .routes(routes!(
            routes::branding::set_logo,
            routes::branding::remove_logo
        ))
        .routes(routes!(
            routes::email::settings,
            routes::email::update_settings
        ))
        .routes(routes!(routes::email::send_test))
        .routes(routes!(routes::password_reset::send))
        .routes(routes!(
            routes::sidebar::default_layout,
            routes::sidebar::update_default_layout
        ))
        .routes(routes!(
            routes::sidebar::company_layout,
            routes::sidebar::update_company_layout,
            routes::sidebar::reset_company_layout
        ))
        .routes(routes!(routes::admin::ping))
        .routes(routes!(routes::users::list, routes::users::create))
        .routes(routes!(routes::users::update, routes::users::delete))
        .routes(routes!(routes::users::avatar))
        .routes(routes!(routes::users::change_my_password))
        .routes(routes!(routes::users::reset_password))
        .routes(routes!(routes::roles::list, routes::roles::create))
        .routes(routes!(routes::roles::update, routes::roles::delete))
        .routes(routes!(routes::groups::list, routes::groups::create))
        .routes(routes!(routes::groups::update, routes::groups::delete))
        .routes(routes!(
            routes::users::set_my_avatar,
            routes::users::remove_my_avatar
        ))
        .routes(routes!(routes::companies::list, routes::companies::create))
        .routes(routes!(routes::companies::get, routes::companies::update))
        .routes(routes!(routes::companies::archive))
        .routes(routes!(routes::home::get))
        .routes(routes!(routes::activity_log::list))
        .routes(routes!(routes::activity_log::categories))
        .routes(routes!(routes::home::set_quick_notes))
        .routes(routes!(routes::home::activity))
        .routes(routes!(routes::companies::shortcuts))
        .routes(routes!(
            routes::companies::logo,
            routes::companies::set_logo,
            routes::companies::remove_logo
        ))
        .routes(routes!(
            routes::companies::favorite,
            routes::companies::unfavorite
        ))
        .routes(routes!(
            routes::companies::list_types,
            routes::companies::create_type
        ))
        .routes(routes!(routes::companies::rename_type))
        .routes(routes!(routes::companies::archive_type))
        .routes(routes!(
            routes::companies::list_statuses,
            routes::companies::create_status
        ))
        .routes(routes!(routes::companies::rename_status))
        .routes(routes!(routes::companies::archive_status))
        .routes(routes!(routes::sites::list, routes::sites::create))
        .routes(routes!(routes::sites::update, routes::sites::delete))
        .merge(rmm::router())
        .merge(remote::router())
}

impl FromRef<AppState> for rmm::Rmm {
    fn from_ref(state: &AppState) -> Self {
        state.rmm.clone()
    }
}

impl FromRef<AppState> for remote::Remote {
    fn from_ref(state: &AppState) -> Self {
        state.remote.clone()
    }
}

struct Parts {
    public: Router<AppState>,
    protected: Router<AppState>,
    doc: utoipa::openapi::OpenApi,
}

fn parts() -> Parts {
    let (public, mut doc) = OpenApiRouter::with_openapi(ApiDoc::openapi())
        .nest("/api/v1", public())
        .split_for_parts();
    let (protected, protected_doc) = OpenApiRouter::new()
        .nest("/api/v1", protected())
        .split_for_parts();
    doc.merge(protected_doc);
    doc.info.version = release::VERSION.to_owned();
    Parts {
        public,
        protected,
        doc,
    }
}

/// The OpenAPI document, as printed by `outpost openapi`.
pub fn openapi() -> utoipa::openapi::OpenApi {
    parts().doc
}

/// Swagger UI, in debug builds only. Loads its assets from a CDN so release
/// builds carry nothing for it; that needs a policy of its own, which the
/// instance-wide one (`outpost serve`) then leaves alone.
#[cfg(debug_assertions)]
async fn swagger_ui() -> impl axum::response::IntoResponse {
    const POLICY: &str = "default-src 'none'; script-src https://unpkg.com 'unsafe-inline'; \
        style-src https://unpkg.com; img-src 'self' data: https://unpkg.com; connect-src 'self'; \
        frame-ancestors 'none'; base-uri 'none'; form-action 'none'";
    (
        [(axum::http::header::CONTENT_SECURITY_POLICY, POLICY)],
        axum::response::Html(
            r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>Outpost API</title>
<link rel="stylesheet" href="https://unpkg.com/swagger-ui-dist@5/swagger-ui.css">
</head>
<body>
<div id="swagger-ui"></div>
<script src="https://unpkg.com/swagger-ui-dist@5/swagger-ui-bundle.js" crossorigin></script>
<script>
window.ui = SwaggerUIBundle({ url: "/api/openapi.json", dom_id: "#swagger-ui", withCredentials: true });
</script>
</body>
</html>"##,
        ),
    )
}

/// The API application: `/api/v1/*`, `/api/openapi.json`, and problem+json 404s
/// for any other `/api/...` path.
pub fn app(state: AppState) -> Router {
    let Parts {
        public,
        protected,
        doc,
    } = parts();
    let protected = protected.route_layer(middleware::from_fn_with_state(
        state.clone(),
        session::require_session,
    ));
    let router = public
        .merge(protected)
        .route("/api/openapi.json", get(move || async move { Json(doc) }));
    #[cfg(debug_assertions)]
    let router = router.route("/api/docs", get(swagger_ui));
    router
        .merge(rmm::downloads())
        .route("/api", axum::routing::any(error::api_not_found))
        .route("/api/{*rest}", axum::routing::any(error::api_not_found))
        .layer(middleware::from_fn_with_state(
            state.trusted_proxies.clone(),
            client_ip::resolve,
        ))
        .with_state(state)
}
