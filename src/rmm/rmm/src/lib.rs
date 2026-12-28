// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The RMM component: everything about watching over and managing devices.
//!
//! It owns devices and their enrollment, and the connection of
//! `outpost-agent`. Later it will own inventory, checks, metrics and alerts,
//! policies, scripts and the terminal, and patching. Its tables are prefixed
//! `rmm_`.
//!
//! It never depends on `remote`, nor `remote` on it: what both need lives in
//! `core/`, `security/`, `database/` or `server/http`. The `api` crate mounts
//! [`router`] behind its session middleware, [`public_router`] in front of it and
//! [`downloads`] beside the API.

mod agent;
mod devices;
mod downloads;
mod enroll;
mod events;
mod policies;
mod status;
mod tokens;

use std::sync::Arc;

use axum::extract::FromRef;
pub use downloads::{AgentFiles, downloads};
use http::{agents::Agents, rate_limit::FailureLimiter};
use utoipa_axum::{router::OpenApiRouter, routes};

/// Unknown tokens, in enrollments and requests for the installer, from one address in 15 minutes.
const TOKEN_FAILURES: u32 = 30;

/// What the component's handlers share.
#[derive(Clone)]
pub struct Rmm {
    pool: db::PgPool,
    agents: Agents,
    files: AgentFiles,
    /// Guesses at enrollment tokens.
    token_failures: Arc<FailureLimiter>,
}

impl Rmm {
    pub fn new(pool: db::PgPool, agents: Agents, files: AgentFiles) -> Self {
        Self {
            pool,
            agents,
            files,
            token_failures: Arc::new(FailureLimiter::new(TOKEN_FAILURES)),
        }
    }
}

/// The routes that need a session, for `api` to mount under `/api/v1`.
pub fn router<S>() -> OpenApiRouter<S>
where
    S: Clone + Send + Sync + 'static,
    Rmm: FromRef<S>,
{
    OpenApiRouter::new()
        .routes(routes!(status::status))
        .routes(routes!(devices::list))
        .routes(routes!(devices::get, devices::update))
        .routes(routes!(devices::archive))
        .routes(routes!(policies::assign_devices))
        .routes(routes!(policies::assign_device))
        .routes(routes!(policies::assign_site))
        .routes(routes!(policies::assign_company))
        .routes(routes!(policies::of_company))
        .routes(routes!(policies::list, policies::create))
        .routes(routes!(policies::get, policies::update, policies::delete))
        .routes(routes!(policies::set_default))
        .routes(routes!(policies::assignments))
        .routes(routes!(tokens::list, tokens::create))
        .routes(routes!(tokens::revoke))
        .routes(routes!(events::stream))
}

/// The routes devices use, which have no session: also under `/api/v1`.
pub fn public_router<S>() -> OpenApiRouter<S>
where
    S: Clone + Send + Sync + 'static,
    Rmm: FromRef<S>,
{
    OpenApiRouter::new()
        .routes(routes!(enroll::enroll))
        .routes(routes!(agent::connect))
}
