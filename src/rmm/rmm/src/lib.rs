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
mod alerts;
mod commands;
mod devices;
mod downloads;
mod enroll;
mod events;
mod inventory;
mod live;
mod mail;
mod metrics;
mod policies;
mod status;
mod tasks;
mod tokens;

use std::sync::{Arc, Mutex};

use axum::extract::{DefaultBodyLimit, FromRef};
pub use commands::{CommandKeys, KeyError};
pub use downloads::{AgentFiles, downloads};
use http::{agents::Agents, rate_limit::FailureLimiter};
pub use mail::Mailing;
use tokio::sync::{Notify, broadcast, mpsc};
use utoipa_axum::{router::OpenApiRouter, routes};

/// Unknown tokens, in enrollments and requests for the installer, from one address in 15 minutes.
const TOKEN_FAILURES: u32 = 30;

/// Events a slow stream may be behind by before it has to start over.
const EVENTS: usize = 4096;

/// What the component's handlers share.
#[derive(Clone)]
pub struct Rmm {
    pool: db::PgPool,
    agents: Agents,
    files: AgentFiles,
    /// Guesses at enrollment tokens.
    token_failures: Arc<FailureLimiter>,
    minutes: metrics::Minutes,
    /// What [`Rmm::run`] takes.
    to_write: Arc<Mutex<Option<mpsc::Receiver<db::metrics::Batch>>>>,
    live: live::Live,
    arriving: inventory::Arriving,
    events: broadcast::Sender<events::Event>,
    /// The setting for how long metrics are kept.
    retention_changed: Arc<Notify>,
    /// There may be e-mail to send.
    mail_due: Arc<Notify>,
    key: Arc<vault::DataKey>,
    command_keys: CommandKeys,
}

impl Rmm {
    /// `key` is the one the SMTP password is sealed with.
    pub fn new(
        pool: db::PgPool,
        agents: Agents,
        files: AgentFiles,
        key: Arc<vault::DataKey>,
        command_keys: CommandKeys,
    ) -> Self {
        let (minutes, to_write) = metrics::channel();
        Self {
            pool,
            agents,
            files,
            token_failures: Arc::new(FailureLimiter::new(TOKEN_FAILURES)),
            minutes,
            to_write: Arc::new(Mutex::new(Some(to_write))),
            live: live::Live::default(),
            arriving: inventory::Arriving::default(),
            events: broadcast::Sender::new(EVENTS),
            retention_changed: Arc::new(Notify::new()),
            mail_due: Arc::new(Notify::new()),
            key,
            command_keys,
        }
    }

    /// The component's own work, beside answering requests. It never ends;
    /// a second call has nothing to do.
    pub async fn run(self) {
        let to_write = self
            .to_write
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        if let Some(to_write) = to_write {
            tokio::join!(
                self.clone().write_minutes(to_write),
                self.clone().keep_streams(),
                self.clone().watch_offline(),
                mail::Mailing::new(self.clone()).run(),
            );
        }
    }

    /// Tells the event streams, if there are any.
    fn publish(&self, event: events::Event) {
        let _ = self.events.send(event);
    }
}

/// The routes that need a session, for `api` to mount under `/api/v1`.
pub fn router<S>() -> OpenApiRouter<S>
where
    S: Clone + Send + Sync + 'static,
    Rmm: FromRef<S>,
{
    let tasks = OpenApiRouter::new()
        .routes(routes!(tasks::list, tasks::create))
        .routes(routes!(tasks::get, tasks::update, tasks::delete))
        .routes(routes!(tasks::duplicate))
        .routes(routes!(tasks::versions))
        .routes(routes!(tasks::version))
        .routes(routes!(tasks::restore))
        .layer(DefaultBodyLimit::max(tasks::MAX_BODY_BYTES));
    OpenApiRouter::new()
        .merge(tasks)
        .routes(routes!(status::status))
        .routes(routes!(devices::list))
        .routes(routes!(devices::get, devices::update))
        .routes(routes!(devices::archive))
        .routes(routes!(metrics::history))
        .routes(routes!(live::watch))
        .routes(routes!(alerts::list))
        .routes(routes!(alerts::acknowledge))
        .routes(routes!(alerts::close))
        .routes(routes!(alerts::acknowledge_one))
        .routes(routes!(alerts::close_one))
        .routes(routes!(mail::settings, mail::update_settings))
        .routes(routes!(inventory::hardware))
        .routes(routes!(inventory::software))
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
