// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Devices and the updates of their systems: telling each device what applies
//! to it, and storing what it says it needs, has and installed.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use db::updates::{Details, Install, Report, Said};
use http::agents::Peer;
use model::{AgentKind, DeviceId, OffsetDateTime};
use patching::{Classification, State};
use serde::Serialize;
use signing::{Command, Purpose};
use tokio::{
    sync::{Mutex as AsyncMutex, mpsc},
    time::{Instant, sleep, timeout_at},
};
use utoipa::ToSchema;
use uuid::Uuid;
use wire::{
    Acknowledge, Message, PatchingState, Queue, Records, UpdateClassification, UpdateDetails,
    UpdateInstall, UpdatePolicyContent, UpdateReportPart, UpdateReportWanted, device_update,
    record, update_install, update_progress,
};

use crate::{
    Rmm,
    events::Event,
    metrics::{clean, clean_to},
};

/// How often it is looked for devices to which something else applies.
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// So many notes of them are worked off in one transaction, so that the first
/// know soon.
const AT_ONCE: i64 = 250;
/// Messages that wait to be stored; devices wait when there are more.
const WAITING: usize = 512;
/// Messages are gathered for this long, and at most this many.
const GATHER: Duration = Duration::from_millis(200);
const MESSAGES_AT_ONCE: usize = 256;
/// Storing is tried again so often when the database does not answer.
const TRIES: u32 = 30;
const TIDY_EVERY: Duration = Duration::from_secs(60 * 60);
/// More than any system has; the rest is left out.
const MOST_UPDATES: usize = 20_000;
/// So many devices are asked for their lists at a time. Storing one takes a
/// while, and a device whose messages wait hears nothing meanwhile.
const LISTS_AT_ONCE: usize = 32;
/// Another device is asked when one has not sent its list by then.
const LIST_WITHIN: Duration = Duration::from_secs(30);
/// Parts that stopped coming are forgotten after this long.
const GIVE_UP: Duration = Duration::from_secs(5 * 60);

/// What a device says, ready to be stored.
#[derive(Debug, Clone)]
pub enum Told {
    Report(Report),
    Installs(Vec<Install>, Acknowledge),
    Said(Box<Said>),
}

pub type Reported = (Peer, Told);

/// What a device does with its updates now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct UpdateProgressView {
    #[schema(inline)]
    pub kind: UpdateProgressKind,
    /// Of the update; empty if it is about none.
    pub title: String,
    pub done: u32,
    pub total: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum UpdateProgressKind {
    Assessing,
    Downloading,
    Installing,
    Restarting,
}

/// A list of which not all parts are here yet.
struct Partial {
    sha256: Vec<u8>,
    next: u32,
    updates: Vec<wire::DeviceUpdate>,
    since: Instant,
}

/// Whose lists the server does not have.
#[derive(Default)]
struct Wanted {
    /// Those that were asked, and when.
    asked: HashMap<DeviceId, Instant>,
    waiting: VecDeque<DeviceId>,
}

impl Wanted {
    fn add(&mut self, device: DeviceId) {
        // One that was asked and comes again has lost its connection since.
        self.asked.remove(&device);
        if !self.waiting.contains(&device) {
            self.waiting.push_back(device);
        }
    }

    /// Whom to ask now, of those that are there.
    fn next(&mut self, is_there: impl Fn(DeviceId) -> bool) -> Vec<DeviceId> {
        let now = Instant::now();
        self.asked
            .retain(|d, at| now < *at + LIST_WITHIN && is_there(*d));
        let mut next = Vec::new();
        while self.asked.len() < LISTS_AT_ONCE
            && let Some(device) = self.waiting.pop_front()
        {
            // One that is not says what it has when it is back.
            if is_there(device) {
                self.asked.insert(device, now);
                next.push(device);
            }
        }
        next
    }
}

/// What is shared by what devices say of their updates.
#[derive(Clone)]
pub struct Updates {
    told: mpsc::Sender<Reported>,
    wanted: Arc<Mutex<Wanted>>,
    arriving: Arc<Mutex<HashMap<DeviceId, Partial>>>,
    progress: Arc<Mutex<HashMap<DeviceId, UpdateProgressView>>>,
    /// Held while policies are sent, so that the last one sent is the latest.
    sending: Arc<AsyncMutex<()>>,
}

pub fn channel() -> (Updates, mpsc::Receiver<Reported>) {
    let (told, reported) = mpsc::channel(WAITING);
    let updates = Updates {
        told,
        wanted: Arc::default(),
        arriving: Arc::default(),
        progress: Arc::default(),
        sending: Arc::default(),
    };
    (updates, reported)
}

fn locked<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(|p| p.into_inner())
}

impl Updates {
    /// Adds a part. Returns the whole once it is complete.
    fn add(&self, device: DeviceId, part: UpdateReportPart) -> Option<Partial> {
        let mut all = locked(&self.arriving);
        all.retain(|_, p| p.since.elapsed() < GIVE_UP);
        if part.index == 0 {
            let whole = Partial {
                sha256: part.sha256.clone(),
                next: 0,
                updates: Vec::new(),
                since: Instant::now(),
            };
            all.insert(device, whole);
        }
        let whole = all.get_mut(&device)?;
        if whole.sha256 != part.sha256 || whole.next != part.index {
            all.remove(&device);
            return None;
        }
        whole.next += 1;
        let room = MOST_UPDATES.saturating_sub(whole.updates.len());
        whole.updates.extend(part.updates.into_iter().take(room));
        if part.last { all.remove(&device) } else { None }
    }

    /// What a connected device does now.
    pub fn progress(&self, device: DeviceId) -> Option<UpdateProgressView> {
        locked(&self.progress).get(&device).cloned()
    }

    /// Notes it; whether it is something else than before.
    fn set_progress(&self, device: DeviceId, now: Option<&UpdateProgressView>) -> bool {
        let mut all = locked(&self.progress);
        let before = match now {
            Some(now) => all.insert(device, now.clone()),
            None => all.remove(&device),
        };
        before.as_ref() != now
    }
}

fn classification(of: UpdateClassification) -> Option<Classification> {
    Some(match of {
        UpdateClassification::SecurityUpdates => Classification::SecurityUpdates,
        UpdateClassification::CriticalUpdates => Classification::CriticalUpdates,
        UpdateClassification::Updates => Classification::Updates,
        UpdateClassification::Drivers => Classification::Drivers,
        UpdateClassification::FeaturePacks => Classification::FeaturePacks,
        UpdateClassification::UpdateRollups => Classification::UpdateRollups,
        UpdateClassification::Tools => Classification::Tools,
        UpdateClassification::FeatureUpdates => Classification::FeatureUpdates,
        UpdateClassification::Unspecified => return None,
    })
}

/// What a device sends is not trusted to be sane.
fn details(d: UpdateDetails) -> Option<Details> {
    let classification = classification(d.classification())?;
    let id = d.update?;
    // The web app makes a link of it.
    let support_url = if d.support_url.starts_with("https://") {
        clean_to(&d.support_url, 500)
    } else {
        String::new()
    };
    Some(Details {
        update: id.id.parse().ok()?,
        revision: id.revision,
        kb: (d.kb > 0).then_some(d.kb),
        title: clean_to(&d.title, 500),
        classification,
        severity: clean_to(&d.severity, 50),
        // Its maker's time, not the device's.
        released_at: (d.released_at > 0)
            .then(|| OffsetDateTime::from_unix_timestamp(d.released_at).ok())
            .flatten(),
        size_bytes: i64::try_from(d.size_bytes).unwrap_or(0),
        needs_restart: d.needs_restart,
        support_url,
    })
}

fn state(of: device_update::State) -> Option<State> {
    Some(match of {
        device_update::State::Needed => State::Needed,
        device_update::State::RestartNeeded => State::RestartNeeded,
        device_update::State::Installed => State::Installed,
        device_update::State::Unspecified => return None,
    })
}

fn report(device: DeviceId, whole: Partial) -> Report {
    Report {
        device,
        sha256: whole.sha256,
        updates: whole
            .updates
            .into_iter()
            .filter_map(|u| {
                let state = state(u.state())?;
                Some((details(u.details?)?, state))
            })
            .collect(),
    }
}

/// A time by the device's clock, in seconds; 0 for none.
fn time(peer: Peer, seconds: i64) -> Option<OffsetDateTime> {
    (seconds > 0)
        .then(|| peer.time(seconds.checked_mul(1000)?))
        .flatten()
}

fn said(peer: Peer, s: PatchingState) -> Said {
    let time = |seconds| time(peer, seconds);
    let now = OffsetDateTime::now_utc();
    let past = |seconds| time(seconds).map(|t| t.min(now));
    Said {
        available: s.available,
        version: i64::try_from(s.policy_version).unwrap_or(0),
        automation: s.automation,
        restored_at: past(s.restored_at),
        held: s.held.iter().take(20).map(|h| clean(h)).collect(),
        settings_problem: clean_to(&s.settings_problem, 1000),
        assessed_at: past(s.assessed_at),
        assessment_failed_at: past(s.assessment_failed_at),
        error_code: (s.error_code != 0).then_some(s.error_code),
        error: clean_to(&s.error, 1000),
        restart_pending_since: past(s.restart_pending_since),
        next_assessment_at: time(s.next_assessment_at),
        next_download_at: time(s.next_download_at),
        next_install_at: time(s.next_install_at),
        next_feature_install_at: time(s.next_feature_install_at),
        next_restart_at: time(s.next_restart_at),
        missing: s
            .missing
            .iter()
            .take(MOST_UPDATES)
            .filter_map(|m| Some((m.id.parse::<Uuid>().ok()?, past(m.since)?)))
            .collect(),
    }
}

fn progress(p: wire::UpdateProgress) -> Option<UpdateProgressView> {
    let kind = match p.kind() {
        update_progress::Kind::Assessing => UpdateProgressKind::Assessing,
        update_progress::Kind::Downloading => UpdateProgressKind::Downloading,
        update_progress::Kind::Installing => UpdateProgressKind::Installing,
        update_progress::Kind::Restarting => UpdateProgressKind::Restarting,
        update_progress::Kind::Unspecified => return None,
    };
    Some(UpdateProgressView {
        kind,
        title: clean_to(&p.title, 500),
        done: p.done,
        total: p.total,
    })
}

fn install(peer: Peer, i: UpdateInstall) -> Option<Install> {
    let succeeded = match i.result() {
        update_install::Result::Succeeded => true,
        update_install::Result::Failed => false,
        update_install::Result::Unspecified => return None,
    };
    let finished_at = peer
        .time(i.finished_at_ms)?
        .min(OffsetDateTime::now_utc())
        .max(OffsetDateTime::UNIX_EPOCH);
    Some(Install {
        id: i.id.parse().ok()?,
        device: peer.device,
        // One that is none is told with it, not left out.
        run: i.run_id.parse().ok(),
        update: details(i.details?)?,
        started_at: peer
            .time(i.started_at_ms)?
            .clamp(OffsetDateTime::UNIX_EPOCH, finished_at),
        finished_at,
        succeeded,
        error_code: (i.error_code != 0).then_some(i.error_code),
        error: clean_to(&i.error, 1000),
        restart_needed: i.restart_needed,
    })
}

impl Rmm {
    async fn told(&self, peer: Peer, told: Told) {
        // It only fails when the server stops.
        let _ = self.updates.told.send((peer, told)).await;
    }

    pub(crate) async fn patching_state(&self, peer: Peer, mut s: PatchingState) {
        let progress = s.progress.take().and_then(progress);
        if self.updates.set_progress(peer.device, progress.as_ref()) {
            self.publish(Event::Progress {
                device: peer.device,
                company: peer.company,
                progress,
            });
        }
        self.told(peer, Told::Said(Box::new(said(peer, s)))).await;
    }

    pub(crate) async fn update_report_hash(
        &self,
        peer: Peer,
        sha256: &[u8],
    ) -> Result<(), db::Error> {
        if sha256.len() == 32 && !db::updates::has_report(&self.pool, peer.device, sha256).await? {
            locked(&self.updates.wanted).add(peer.device);
            self.ask_for_lists();
        }
        Ok(())
    }

    fn ask_for_lists(&self) {
        let is_there = |d| self.agents.is_online(d, AgentKind::Rmm);
        let next = locked(&self.updates.wanted).next(is_there);
        for device in next {
            self.agents
                .say(device, AgentKind::Rmm, UpdateReportWanted {});
        }
    }

    pub(crate) async fn update_report_part(&self, peer: Peer, part: UpdateReportPart) {
        if part.sha256.len() == 32
            && let Some(whole) = self.updates.add(peer.device, part)
        {
            self.told(peer, Told::Report(report(peer.device, whole)))
                .await;
        }
    }

    pub(crate) async fn take_installs(&self, peer: Peer, records: Records) {
        let Some(last) = records.records.last() else {
            return;
        };
        let acknowledge = Acknowledge {
            queue: Queue::Installs.into(),
            queue_id: records.queue_id,
            sequence: last.sequence,
        };
        let installs = records
            .records
            .into_iter()
            .filter_map(|r| match r.body {
                Some(record::Body::UpdateInstall(i)) => install(peer, i),
                _ => None,
            })
            .collect();
        self.told(peer, Told::Installs(installs, acknowledge)).await;
    }

    /// Stores what devices say of their updates, all that arrives within a
    /// moment at once. The only task that does.
    pub(crate) async fn write_updates(self, mut reported: mpsc::Receiver<Reported>) {
        // What is stored of each device already: they repeat it.
        let mut known: HashMap<DeviceId, Said> = HashMap::new();
        let mut messages = Vec::new();
        loop {
            if reported.recv_many(&mut messages, MESSAGES_AT_ONCE).await == 0 {
                return;
            }
            let until = Instant::now() + GATHER;
            while messages.len() < MESSAGES_AT_ONCE {
                let room = MESSAGES_AT_ONCE - messages.len();
                match timeout_at(until, reported.recv_many(&mut messages, room)).await {
                    Ok(n) if n > 0 => {}
                    _ => break,
                }
            }
            for attempt in 1..=TRIES {
                let Err(e) = self.store_updates(&messages, &mut known).await else {
                    break;
                };
                tracing::warn!(error = %e, "storing what devices say of their updates failed");
                if e.is_refusal() {
                    // One of them is the reason.
                    if messages.len() > 1 {
                        for message in &messages {
                            let one = std::slice::from_ref(message);
                            if let Err(e) = self.store_updates(one, &mut known).await {
                                tracing::warn!(error = %e, device = %message.0.device,
                                    "storing what a device says of its updates failed");
                            }
                        }
                    }
                    break;
                }
                if attempt < TRIES {
                    sleep(Duration::from_secs(1)).await;
                }
            }
            {
                let mut wanted = locked(&self.updates.wanted);
                for (peer, told) in &messages {
                    if matches!(told, Told::Report(_)) {
                        wanted.asked.remove(&peer.device);
                    }
                }
            }
            self.ask_for_lists();
            messages.clear();
        }
    }

    async fn store_updates(
        &self,
        messages: &[Reported],
        known: &mut HashMap<DeviceId, Said>,
    ) -> Result<(), db::Error> {
        // The last word of each device counts.
        let mut reports: HashMap<DeviceId, &Report> = HashMap::new();
        let mut says: HashMap<DeviceId, &Said> = HashMap::new();
        let mut installs: Vec<Install> = Vec::new();
        for (peer, told) in messages {
            match told {
                Told::Report(r) => {
                    reports.insert(peer.device, r);
                }
                Told::Said(s) => {
                    says.insert(peer.device, s);
                }
                Told::Installs(i, _) => installs.extend(i.iter().cloned()),
            }
        }
        let mut touched: HashSet<DeviceId> = reports.keys().copied().collect();
        touched.extend(installs.iter().map(|i| i.device));
        for device in &touched {
            // Which updates are missing may be news to the new rows.
            known.remove(device);
        }
        says.retain(|device, said| known.get(device) != Some(*said));
        if !touched.is_empty() || !says.is_empty() {
            let mut tx = self.pool.begin().await?;
            db::updates::lock(&mut tx).await?;
            if !reports.is_empty() {
                let reports: Vec<Report> = reports.into_values().cloned().collect();
                db::updates::report(&mut tx, &reports).await?;
            }
            db::updates::record(&mut tx, &installs).await?;
            for (device, said) in &says {
                if db::updates::say(&mut tx, *device, said).await? {
                    touched.insert(*device);
                }
            }
            tx.commit().await?;
        }
        known.extend(says.into_iter().map(|(d, s)| (d, s.clone())));
        for (peer, told) in messages {
            if let Told::Installs(_, acknowledge) = told {
                self.agents.say(peer.device, AgentKind::Rmm, *acknowledge);
            }
        }
        self.patching_changed(touched).await
    }

    /// Tells whoever is watching how these devices stand now.
    async fn patching_changed(
        &self,
        devices: impl IntoIterator<Item = DeviceId>,
    ) -> Result<(), db::Error> {
        let devices: Vec<DeviceId> = devices.into_iter().collect();
        if !devices.is_empty() && self.events.receiver_count() > 0 {
            let standing = db::updates::standing(&self.pool, &devices).await?;
            self.publish(Event::Patching(standing.into()));
        }
        Ok(())
    }

    /// Keeps what applies to each device current, and tells it.
    pub(crate) async fn keep_updates(self) {
        loop {
            // In case one that was asked did not answer.
            self.ask_for_lists();
            match self.settle_updates().await {
                Ok(true) => sleep(LOOK_EVERY).await,
                Ok(false) => {}
                Err(e) => {
                    tracing::error!(error = %e, "working out how devices are to be updated failed");
                    sleep(LOOK_EVERY * 10).await;
                }
            }
        }
    }

    /// Whether nothing is left to do.
    async fn settle_updates(&self) -> Result<bool, db::Error> {
        let mut tx = self.pool.begin().await?;
        let devices = db::updates::take_changed(&mut *tx, AT_ONCE).await?;
        if devices.is_empty() {
            return Ok(true);
        }
        db::updates::lock(&mut tx).await?;
        let changed = db::updates::settle(&mut tx, &devices).await?;
        tx.commit().await?;
        self.send_update_policies(&changed, false).await?;
        self.patching_changed(changed).await?;
        Ok(false)
    }

    /// Sends these devices what applies to them, if they are connected and
    /// take this server's commands; also what they have already with `again`.
    pub(crate) async fn send_update_policies(
        &self,
        devices: &[DeviceId],
        again: bool,
    ) -> Result<(), db::Error> {
        let connected: Vec<DeviceId> = devices
            .iter()
            .copied()
            .filter(|d| self.agents.is_online(*d, AgentKind::Rmm))
            .collect();
        if connected.is_empty() {
            return Ok(());
        }
        let _sending = self.updates.sending.lock().await;
        let key = self.command_keys.public().to_bytes();
        for a in db::updates::to_send(&self.pool, &key, &connected, again).await? {
            let Some(expires_at) =
                self.agents
                    .until(a.device, AgentKind::Rmm, wire::COMMAND_GOOD_FOR)
            else {
                continue;
            };
            let content = UpdatePolicyContent {
                settings: a.settings.map(|s| s.to_string()).unwrap_or_default(),
                excluded: a.excluded,
            }
            .encode_to_vec();
            let version = a.version.unsigned_abs();
            let signature = self.command_keys.sign(&Command {
                purpose: Purpose::UpdatePolicy,
                device_id: &a.device.to_string(),
                id: &version.to_string(),
                expires_at,
                content: &content,
            });
            self.agents.say(
                a.device,
                AgentKind::Rmm,
                wire::UpdatePolicy {
                    version,
                    expires_at,
                    signature: signature.to_vec(),
                    content,
                },
            );
        }
        Ok(())
    }

    /// Removes installs older than a year.
    pub(crate) async fn tidy_updates(self) {
        loop {
            match db::updates::remove_old(&self.pool).await {
                Ok(n) if n > 0 => tracing::info!(installs = n, "removed old update history"),
                Ok(_) => {}
                Err(e) => tracing::warn!(error = %e, "removing old update history failed"),
            }
            sleep(TIDY_EVERY).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn few_devices_are_asked_at_a_time() {
        let mut wanted = Wanted::default();
        let devices: Vec<DeviceId> = (0..LISTS_AT_ONCE + 3).map(|_| DeviceId::new()).collect();
        for d in devices.iter().chain(&devices) {
            wanted.add(*d);
        }
        // The first is not connected any more.
        let there = |d| d != devices[0];
        assert_eq!(wanted.next(there), devices[1..=LISTS_AT_ONCE]);
        assert_eq!(wanted.next(there), []);
        wanted.asked.remove(&devices[4]);
        assert_eq!(wanted.next(there), devices[LISTS_AT_ONCE + 1..][..1]);
        // One that comes again is asked again, after those before it.
        wanted.add(devices[5]);
        assert_eq!(wanted.next(there), devices[LISTS_AT_ONCE + 2..]);
        // The others do not answer.
        tokio::time::advance(LIST_WITHIN).await;
        assert_eq!(wanted.next(there), [devices[5]]);
    }
}
