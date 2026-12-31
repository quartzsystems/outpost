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
mod communicator;
mod deliver;
mod device_views;
mod devices;
mod downloads;
mod enroll;
mod events;
mod exclusions;
mod groups;
mod guests;
mod icons;
mod inventory;
mod jobs;
mod live;
mod mail;
mod metrics;
mod packages;
mod patch_jobs;
mod patching;
mod policies;
mod runs;
mod schedule;
mod scheduled;
mod start;
mod status;
mod tasks;
mod terminals;
mod tokens;
mod uninstall;
mod updates;

use std::sync::{Arc, Mutex};

use axum::extract::{DefaultBodyLimit, FromRef};
pub use downloads::downloads;
use futures_util::{FutureExt, future::join_all};
use http::{agents::Agents, commands::CommandKeys, files::AgentFiles, rate_limit::FailureLimiter};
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
    guests_arriving: guests::Arriving,
    events: broadcast::Sender<events::Event>,
    /// The setting for how long metrics are kept.
    retention_changed: Arc<Notify>,
    /// There may be e-mail to send.
    mail_due: Arc<Notify>,
    key: Arc<vault::DataKey>,
    command_keys: CommandKeys,
    deliveries: deliver::Deliveries,
    reported: mpsc::Sender<runs::Reported>,
    /// What the tasks behind the two above take.
    for_runs: Arc<Mutex<Option<ForRuns>>>,
    watching: runs::Watching,
    counting: runs::Counting,
    /// The setting for how long output is kept.
    output_days_changed: Arc<Notify>,
    /// Something may be due sooner than it was.
    schedules_changed: Arc<Notify>,
    terminals: terminals::Terminals,
    /// Of a company or a site: devices show them.
    names_changed: Arc<Notify>,
    updates: patching::Updates,
    /// What the task behind it takes.
    for_updates: Arc<Mutex<Option<mpsc::Receiver<patching::Reported>>>>,
}

type ForRuns = (
    mpsc::UnboundedReceiver<deliver::Deliver>,
    mpsc::Receiver<runs::Reported>,
);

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
        let (deliveries, to_deliver) = mpsc::unbounded_channel();
        let (reported, reports) = runs::channel();
        let (updates, of_updates) = patching::channel();
        Self {
            pool,
            agents,
            files,
            token_failures: Arc::new(FailureLimiter::new(TOKEN_FAILURES)),
            minutes,
            to_write: Arc::new(Mutex::new(Some(to_write))),
            live: live::Live::default(),
            arriving: inventory::Arriving::default(),
            guests_arriving: guests::Arriving::default(),
            events: broadcast::Sender::new(EVENTS),
            retention_changed: Arc::new(Notify::new()),
            mail_due: Arc::new(Notify::new()),
            key,
            command_keys,
            deliveries,
            reported,
            for_runs: Arc::new(Mutex::new(Some((to_deliver, reports)))),
            watching: runs::Watching::default(),
            counting: runs::Counting::default(),
            output_days_changed: Arc::new(Notify::new()),
            schedules_changed: Arc::new(Notify::new()),
            terminals: terminals::Terminals::default(),
            names_changed: Arc::new(Notify::new()),
            updates,
            for_updates: Arc::new(Mutex::new(Some(of_updates))),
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
        let for_runs = self
            .for_runs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        let for_updates = self
            .for_updates
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        if let (Some(to_write), Some((to_deliver, reports)), Some(of_updates)) =
            (to_write, for_runs, for_updates)
        {
            if let Err(e) = db::terminals::end_all(&self.pool).await {
                tracing::error!(error = %e, "noting that terminals ended failed");
            }
            // Each on its own, or the compiler loses track of what may be sent.
            join_all([
                self.clone().write_minutes(to_write).boxed(),
                self.clone().keep_streams().boxed(),
                self.clone().watch_offline().boxed(),
                mail::Mailing::new(self.clone()).run().boxed(),
                self.clone().deliver(to_deliver).boxed(),
                self.clone().write_runs(reports).boxed(),
                self.clone().count_jobs().boxed(),
                self.clone().tidy_runs().boxed(),
                self.clone().keep_schedules().boxed(),
                self.clone().keep_groups().boxed(),
                self.clone().keep_matches().boxed(),
                self.clone().keep_communicators().boxed(),
                self.clone().keep_updates().boxed(),
                self.clone().write_updates(of_updates).boxed(),
                self.clone().tidy_updates().boxed(),
            ])
            .await;
        }
    }

    /// A company or a site has another name: call it once that is committed.
    pub fn names_changed(&self) {
        self.names_changed.notify_one();
    }

    /// Tells the event streams, if there are any.
    fn publish(&self, event: events::Event) {
        let _ = self.events.send(event);
    }
}

/// The routes that need a session, for `api` to mount under `/api/v1`. In
/// parts: without optimizing, one function for all needs most of a thread's
/// stack.
pub fn router<S>() -> OpenApiRouter<S>
where
    S: Clone + Send + Sync + 'static,
    Rmm: FromRef<S>,
{
    OpenApiRouter::new()
        .merge(device_routes())
        .merge(automation_routes())
        .merge(policy_routes())
}

/// Devices, what is measured on them, and alerts.
fn device_routes<S>() -> OpenApiRouter<S>
where
    S: Clone + Send + Sync + 'static,
    Rmm: FromRef<S>,
{
    OpenApiRouter::new()
        .routes(routes!(status::status))
        .routes(routes!(devices::list))
        .routes(routes!(devices::search))
        .routes(routes!(device_views::list, device_views::create))
        .routes(routes!(device_views::update, device_views::delete))
        .routes(routes!(device_views::star))
        .routes(routes!(devices::get, devices::update))
        .routes(routes!(devices::archive))
        .routes(routes!(uninstall::order))
        .routes(routes!(uninstall::cancel))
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
        .routes(routes!(guests::list))
        .routes(routes!(guests::hypervisor))
        .routes(routes!(tokens::list, tokens::create))
        .routes(routes!(tokens::revoke))
        .routes(routes!(events::stream))
}

/// Tasks, by hand and on schedule, and terminals.
fn automation_routes<S>() -> OpenApiRouter<S>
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
        .routes(routes!(jobs::list, jobs::create))
        .routes(routes!(jobs::preview))
        .routes(routes!(jobs::starters))
        .routes(routes!(jobs::get))
        .routes(routes!(jobs::runs))
        .routes(routes!(jobs::cancel))
        .routes(routes!(jobs::again))
        .routes(routes!(jobs::of_device))
        .routes(routes!(jobs::watch))
        .routes(routes!(jobs::run))
        .routes(routes!(jobs::output))
        .routes(routes!(jobs::cancel_run))
        .routes(routes!(jobs::settings, jobs::update_settings))
        .routes(routes!(scheduled::list, scheduled::create))
        .routes(routes!(
            scheduled::get,
            scheduled::update,
            scheduled::delete
        ))
        .routes(routes!(scheduled::pause))
        .routes(routes!(scheduled::resume))
        .routes(routes!(scheduled::firings))
        .routes(routes!(terminals::create))
        .routes(routes!(terminals::list))
        .routes(routes!(terminals::attach))
        .routes(routes!(terminals::connect))
        .routes(routes!(terminals::end))
}

/// Policies, packages and groups, and what they do about updates.
fn policy_routes<S>() -> OpenApiRouter<S>
where
    S: Clone + Send + Sync + 'static,
    Rmm: FromRef<S>,
{
    OpenApiRouter::new()
        .routes(routes!(groups::list, groups::create))
        .routes(routes!(groups::preview))
        .routes(routes!(groups::get, groups::update, groups::delete))
        .routes(routes!(groups::add_devices))
        .routes(routes!(groups::remove_devices))
        .routes(routes!(groups::used_by))
        .routes(routes!(groups::of_device))
        .routes(routes!(packages::list, packages::create))
        .routes(routes!(packages::get, packages::update, packages::delete))
        .routes(routes!(packages::set_default))
        .routes(routes!(packages::sites, packages::assign))
        .routes(routes!(policies::list, policies::create))
        .routes(routes!(policies::get, policies::update, policies::delete))
        .routes(routes!(policies::set_default))
        .routes(routes!(
            communicator::icon,
            communicator::set_icon,
            communicator::remove_icon
        ))
        .routes(routes!(exclusions::list, exclusions::create))
        .routes(routes!(exclusions::delete))
        .routes(routes!(exclusions::get, exclusions::update))
        .routes(routes!(patch_jobs::create))
        .routes(routes!(patch_jobs::preview))
        .routes(routes!(patch_jobs::install))
        .routes(routes!(patch_jobs::cancel))
        .routes(routes!(patch_jobs::history))
        .routes(routes!(updates::list))
        .routes(routes!(updates::grouped))
        .routes(routes!(updates::of_device))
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
        .routes(routes!(terminals::connect_device))
}
