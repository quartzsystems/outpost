// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The whole of it, over an updater that only pretends.

#![allow(clippy::unwrap_used)]

use std::sync::atomic::{AtomicBool, AtomicI64};

use jiff::{Timestamp, ToSpan, tz::TimeZone};
use patching::{Classification, Kb, Mode, Schedule};
use signing::Key;
use updates::fake::Fake;
use wire::{UpdateInstall, agent_message, record, update_install};

use super::*;
use crate::store::Begun;

const DEVICE: &str = "0190a0a0-0000-7000-8000-000000000000";
const LIMIT: Duration = Duration::from_secs(20);

/// A daily span that begins and ends so many hours from now.
fn span(from: i64, to: i64) -> Schedule {
    let at = |hours: i64| {
        let at = Timestamp::now().checked_add(hours.hours()).unwrap();
        let at = at.to_zoned_datetime(TimeZone::system());
        format!("{:02}:{:02}", at.hour(), at.minute())
    };
    Schedule {
        repeat: patching::Repeat::Daily,
        from: at(from),
        to: at(to),
    }
}

fn update(id: &str, classification: Classification) -> Found {
    Found {
        update: Update {
            id: UpdateId {
                id: id.into(),
                revision: 1,
            },
            kb: id.strip_prefix("kb").map(|n| Kb(n.parse().unwrap())),
            title: format!("Update {id}"),
            classification,
            severity: String::new(),
            released: None,
            size: 1,
            needs_restart: id.ends_with('9'),
            support_url: String::new(),
        },
        state: State::Needed,
        downloaded: false,
    }
}

struct Bed {
    dir: tempfile::TempDir,
    server: Key,
    fake: Arc<Fake>,
    system: System,
    started: Arc<AtomicI64>,
    signed_in: Arc<AtomicBool>,
    outbox: Outbox,
    queues: Queues,
    connected: watch::Sender<Option<Policy>>,
    revoked: watch::Sender<bool>,
    turn: Arc<Semaphore>,
    messages: mpsc::UnboundedSender<Message>,
    patched: watch::Sender<Option<Patched>>,
    work: JoinHandle<()>,
    /// Nothing is due.
    settings: Settings,
    version: u64,
}

impl Bed {
    fn new(updates: Vec<Found>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let server = Key::generate().unwrap();
        Identity {
            server_url: "https://outpost.example.com".into(),
            device_id: DEVICE.into(),
            key: Key::generate().unwrap(),
            command_key: Some(server.public()),
        }
        .save(&dir.path().join("device.toml"))
        .unwrap();
        let fake = Arc::new(Fake::new(updates));
        let started = Arc::new(AtomicI64::new(0));
        let signed_in = Arc::new(AtomicBool::new(false));
        let (s, i) = (started.clone(), signed_in.clone());
        let system = System {
            updater: Some(fake.clone()),
            started: Arc::new(move || s.load(Ordering::Relaxed)),
            signed_in: Arc::new(move || i.load(Ordering::Relaxed)),
        };
        let mut settings = Settings::new(false);
        settings.automation = true;
        settings.download = span(3, 4);
        settings.install = span(3, 4);
        settings.reboot.schedule = span(3, 4);
        let mut bed = Self {
            queues: Queues::open(dir.path()),
            dir,
            server,
            fake,
            system,
            started,
            signed_in,
            outbox: Outbox::default(),
            connected: watch::Sender::new(None),
            revoked: watch::Sender::new(false),
            turn: Arc::new(Semaphore::new(1)),
            messages: mpsc::unbounded_channel().0,
            patched: watch::Sender::new(None),
            work: tokio::spawn(async {}),
            settings,
            version: 0,
        };
        bed.start();
        bed
    }

    fn start(&mut self) {
        let (say, messages) = mpsc::unbounded_channel();
        self.messages = say;
        self.work = tokio::spawn(patcher(With {
            system: self.system.clone(),
            outbox: self.outbox.clone(),
            queues: self.queues.clone(),
            state: self.dir.path().to_owned(),
            identity: self.dir.path().join("device.toml"),
            policy: self.connected.subscribe(),
            revoked: self.revoked.subscribe(),
            turn: self.turn.clone(),
            messages,
            patched: self.patched.clone(),
            busy: watch::Sender::new(false),
        }));
    }

    async fn stop(&mut self) {
        self.work.abort();
        let _ = (&mut self.work).await;
    }

    fn store(&self) -> Store {
        Store::open(updates::record_directory(self.dir.path())).unwrap()
    }

    /// A new policy of these settings, or none.
    fn policy(&mut self, settings: Option<&Settings>, excluded: &[i32]) {
        self.version += 1;
        let content = UpdatePolicyContent {
            settings: settings.map_or_else(String::new, |s| serde_json::to_string(s).unwrap()),
            excluded: excluded.to_vec(),
        }
        .encode_to_vec();
        let expires_at = link::clock_ms() / 1000 + 60;
        let signature = Command {
            purpose: Purpose::UpdatePolicy,
            device_id: DEVICE,
            id: &self.version.to_string(),
            expires_at,
            content: &content,
        }
        .sign(&self.server)
        .to_vec();
        self.messages
            .send(Message::Policy(wire::UpdatePolicy {
                version: self.version,
                expires_at,
                signature,
                content,
            }))
            .unwrap();
    }

    fn order(&self, run: &str, what: What) -> oneshot::Receiver<Answer> {
        let (done, answer) = oneshot::channel();
        let run = run.to_owned();
        self.messages
            .send(Message::Order(Order { run, what, done }))
            .unwrap();
        answer
    }

    fn state(&self) -> PatchingState {
        self.outbox
            .messages()
            .into_iter()
            .rev()
            .find_map(|m| match m.body {
                Some(agent_message::Body::PatchingState(s)) => Some(s),
                _ => None,
            })
            .unwrap_or_default()
    }

    async fn until(&self, what: &str, ok: impl Fn(&Self) -> bool) {
        let began = tokio::time::Instant::now();
        while !ok(self) {
            assert!(began.elapsed() < LIMIT, "{what}: {:?}", self.state());
            sleep(Duration::from_millis(10)).await;
        }
    }

    /// Until it goes by the last policy and has nothing to do.
    async fn settled(&self) {
        self.until("settled", |b| {
            let s = b.state();
            s.policy_version == b.version
                && s.automation
                    == b.store()
                        .policy()
                        .is_some_and(|p| read_policy(&p).unwrap().automation().is_some())
                // It says so once it is about to change the settings, and
                // that they are no longer the old ones when it has.
                && (!s.automation || s.restored_at == 0)
                && s.progress.is_none()
                && (s.assessed_at > 0 || s.next_assessment_at == 0)
        })
        .await;
    }

    fn installs(&self) -> Vec<UpdateInstall> {
        self.queues
            .bodies()
            .into_iter()
            .filter_map(|b| match b {
                record::Body::UpdateInstall(i) => Some(i),
                _ => None,
            })
            .collect()
    }

    fn installed(&self) -> Vec<String> {
        self.fake.installs().into_iter().map(|i| i.id).collect()
    }
}

fn some() -> Vec<Found> {
    vec![
        update("kb5000001", Classification::SecurityUpdates),
        update("kb5000009", Classification::Updates),
        update("kb5000003", Classification::Drivers),
    ]
}

#[tokio::test]
async fn it_assesses_and_reports_and_installs_nothing() {
    let mut bed = Bed::new(some());
    // Without a policy it only says that it is there.
    bed.until("there", |b| b.state().available).await;
    assert_eq!(bed.state().next_assessment_at, 0);
    bed.policy(Some(&bed.settings.clone()), &[]);
    bed.settled().await;
    let s = bed.state();
    assert!(s.next_install_at > link::clock_ms() / 1000);
    assert!(s.next_assessment_at > s.assessed_at);
    assert_eq!((s.next_restart_at, s.next_feature_install_at), (0, 0));
    assert!(bed.fake.installs().is_empty() && bed.fake.downloads().is_empty());

    // The list, once the server wants it.
    let hash = bed
        .outbox
        .messages()
        .into_iter()
        .find_map(|m| match m.body {
            Some(agent_message::Body::UpdateReportHash(h)) => Some(h.sha256),
            _ => None,
        });
    bed.messages.send(Message::ReportWanted).unwrap();
    let parts = |b: &Bed| -> Vec<wire::UpdateReportPart> {
        b.outbox
            .messages()
            .into_iter()
            .filter_map(|m| match m.body {
                Some(agent_message::Body::UpdateReportPart(p)) => Some(p),
                _ => None,
            })
            .collect()
    };
    bed.until("the list", |b| !parts(b).is_empty()).await;
    let parts = parts(&bed);
    assert_eq!(parts[0].updates.len(), 3);
    assert!(parts[0].last && Some(&parts[0].sha256) == hash.as_ref());

    // Without its source it says so, and forgets nothing.
    bed.fake.source_failing(Some(Failure::new(-1, "no server")));
    let answer = bed.order("r1", What::Assess).await.unwrap();
    assert_eq!(answer, Answer::Failed("no server".into()));
    bed.until("failed", |b| b.state().assessment_failed_at > 0)
        .await;
    let failed = bed.state();
    assert_eq!((failed.error_code, &*failed.error), (-1, "no server"));
    assert_eq!(failed.assessed_at, s.assessed_at);

    // It goes on after a restart of the agent.
    bed.stop().await;
    bed.outbox = Outbox::default();
    bed.start();
    bed.until("again", |b| b.state().policy_version == 1).await;
    assert_eq!(bed.state().assessed_at, s.assessed_at);
}

#[tokio::test]
async fn a_span_installs_what_is_deployed_and_a_restart_follows() {
    let mut bed = Bed::new(some());
    bed.fake
        .failing("kb5000001", Some(Failure::new(1603, "no space")));
    bed.signed_in.store(true, Ordering::Relaxed);
    let mut settings = bed.settings.clone();
    settings.install = span(-2, 2);
    // Somebody runs a task.
    let turn = bed.turn.clone().try_acquire_owned().unwrap();
    bed.policy(Some(&settings), &[]);
    bed.settled().await;
    sleep(Duration::from_millis(200)).await;
    assert!(bed.fake.installs().is_empty());
    drop(turn);
    bed.until("installed", |b| b.installs().len() == 2).await;
    bed.settled().await;
    assert_eq!(bed.installed(), ["kb5000009"]);
    let told = bed.installs();
    for i in &told {
        let failed = i.details.as_ref().unwrap().kb == 5_000_001;
        assert_eq!(i.result() == update_install::Result::Failed, failed);
        assert_eq!(i.error_code, if failed { 1603 } else { 0 });
        assert_eq!(i.restart_needed, !failed);
        assert_eq!(i.run_id, "");
    }
    // Not again in this span.
    sleep(TICK + Duration::from_millis(500)).await;
    assert_eq!(bed.installs().len(), 2);
    bed.until("pending", |b| b.state().restart_pending_since > 0)
        .await;
    assert!(bed.state().next_restart_at > 0);
    // The checks know it too.
    let patched = bed.patched.borrow().unwrap();
    assert_eq!(
        patched.restart_pending_since,
        bed.state().restart_pending_since
    );
    assert_eq!(patched.missing, 0);

    // The next restart is due, but somebody works there.
    settings.reboot.schedule = span(-1, 1);
    bed.policy(Some(&settings), &[]);
    bed.settled().await;
    assert_eq!(bed.fake.restarts(), 0);
    settings.reboot.skip_while_signed_in = false;
    bed.policy(Some(&settings), &[]);
    bed.until("restarted", |b| b.fake.restarts() == 1).await;
    // It comes back, and is assessed again.
    let before = bed.state().assessed_at;
    bed.stop().await;
    sleep(Duration::from_millis(1100)).await;
    let now = link::clock_ms() / 1000;
    bed.started.store(now, Ordering::Relaxed);
    let mut kept = bed.store().kept();
    kept.tried_at -= 2 * AFTER_START;
    bed.store().keep(&kept);
    bed.started.store(now - AFTER_START, Ordering::Relaxed);
    bed.start();
    bed.until("assessed", |b| b.state().assessed_at > before)
        .await;
    sleep(TICK).await;
    assert_eq!(bed.fake.restarts(), 1);
}

#[tokio::test]
async fn a_download_span_only_downloads() {
    let mut bed = Bed::new(some());
    let mut settings = bed.settings.clone();
    settings.download = span(-2, 2);
    bed.policy(Some(&settings), &[5_000_009]);
    bed.until("fetched", |b| b.fake.downloads().len() == 1)
        .await;
    bed.settled().await;
    assert_eq!(bed.fake.downloads()[0].id, "kb5000001");
    assert!(bed.fake.installs().is_empty());
}

#[tokio::test]
async fn an_exclusion_stops_what_has_not_started() {
    let mut bed = Bed::new(some());
    bed.fake.takes(Duration::from_millis(1500));
    let mut settings = bed.settings.clone();
    settings.install = span(-2, 2);
    bed.policy(Some(&settings), &[]);
    let progress = |b: &Bed| b.state().progress.unwrap_or_default();
    bed.until("started", |b| progress(b).title == "Update kb5000001")
        .await;
    bed.policy(Some(&settings), &[5_000_009]);
    bed.until("one", |b| b.installs().len() == 1).await;
    bed.settled().await;
    assert_eq!(bed.installed(), ["kb5000001"]);
    // No longer excluded, it is installed in the same span.
    bed.policy(Some(&settings), &[]);
    bed.until("both", |b| b.installs().len() == 2).await;
}

#[tokio::test]
async fn people_install_whatever_the_policy_says() {
    let mut bed = Bed::new(some());
    // Without any policy.
    let id = |id: &str| UpdateId {
        id: id.into(),
        revision: 1,
    };
    let answer = bed.order("r1", What::InstallAll).await.unwrap();
    assert_eq!(
        answer,
        Answer::Succeeded("nothing had to be installed".into())
    );
    let one = What::Install(vec![id("kb5000003")]);
    let answer = bed.order("r2", one.clone()).await.unwrap();
    assert_eq!(answer, Answer::Succeeded("1 update installed".into()));
    assert_eq!(bed.installs()[0].run_id, "r2");
    let again = bed.order("r3", one).await.unwrap();
    assert!(matches!(again, Answer::Succeeded(_)));

    // With automation off everything it would install, but for exclusions.
    let mut settings = bed.settings.clone();
    settings.automation = false;
    bed.policy(Some(&settings), &[5_000_001]);
    let answer = bed.order("r4", What::InstallAll).await.unwrap();
    assert_eq!(
        answer,
        Answer::Succeeded("1 update installed; the device needs a restart".into())
    );
    // An exclusion does not keep a person from it.
    bed.fake.failing("kb5000001", Some(Failure::new(2, "no")));
    let answer = bed.order("r5", What::Install(vec![id("kb5000001")]));
    assert_eq!(
        answer.await.unwrap(),
        Answer::Failed("1 update failed, 0 installed; KB5000001: no".into())
    );
    assert_eq!(bed.installed(), ["kb5000003", "kb5000009"]);

    // A run that is stopped finishes the update it is at.
    bed.fake.failing("kb5000001", None);
    bed.fake.put(update("kb5000005", Classification::Updates));
    bed.fake.takes(Duration::from_millis(1000));
    bed.order("r6", What::Assess).await.unwrap();
    let both = What::Install(vec![id("kb5000001"), id("kb5000005")]);
    let answer = bed.order("r7", both);
    let waits = bed.order("r8", What::Restart);
    bed.until("under way", |b| {
        b.state().progress.is_some_and(|p| !p.title.is_empty())
    })
    .await;
    for run in ["r8", "r7"] {
        bed.messages.send(Message::Stop(run.into())).unwrap();
    }
    assert_eq!(waits.await.unwrap(), Answer::Cancelled);
    assert_eq!(answer.await.unwrap(), Answer::Cancelled);
    assert_eq!(bed.fake.installs().len(), 3);
    assert_eq!(bed.fake.restarts(), 0);
    let answer = bed.order("r9", What::Restart).await.unwrap();
    assert_eq!(answer, Answer::Succeeded(String::new()));
    assert_eq!(bed.fake.restarts(), 1);
}

#[tokio::test]
async fn what_was_interrupted_is_not_begun_again_but_looked_up() {
    let mut bed = Bed::new(some());
    bed.stop().await;
    let begun = |id: &str, n: i64| Begun {
        id: format!("0190a0a0-0000-7000-8000-00000000000{n}"),
        run: String::new(),
        details: report::details(&update(id, Classification::Updates).update).encode_to_vec(),
        at: link::clock_ms(),
    };
    let store = bed.store();
    store
        .note_begun(&[begun("kb5000001", 1), begun("kb5000009", 2)])
        .unwrap();
    // The system had finished one of them.
    bed.fake.put(Found {
        state: State::Installed,
        ..update("kb5000009", Classification::Updates)
    });
    // It cannot be asked at first.
    bed.fake.source_failing(Some(Failure::new(1, "not yet")));
    let mut settings = bed.settings.clone();
    settings.install = span(-2, 2);
    bed.start();
    bed.policy(Some(&settings), &[]);
    bed.until("tried", |b| b.state().assessment_failed_at > 0)
        .await;
    assert!(bed.installs().is_empty());
    assert!(bed.fake.installs().is_empty());
    bed.fake.source_failing(None);
    bed.order("r1", What::Assess).await.unwrap();
    bed.until("told", |b| b.installs().len() >= 2).await;
    let told = bed.installs();
    let of = |n: usize| (told[n].id.chars().last(), told[n].result());
    assert_eq!(of(0), (Some('1'), update_install::Result::Failed));
    assert_eq!(told[0].error, "It was interrupted.");
    assert_eq!(of(1), (Some('2'), update_install::Result::Succeeded));
    assert!(bed.store().begun().is_empty());
    // The span is open still: it is tried again, once, as a new install.
    bed.until("done", |b| !b.fake.installs().is_empty()).await;
    assert_eq!(bed.installed(), ["kb5000001"]);
}

#[tokio::test]
async fn the_system_gets_back_what_it_had() {
    let mut bed = Bed::new(some());
    let before = bed.fake.settings();
    let on = bed.settings.clone();
    let mut off = on.clone();
    off.automation = false;
    for how in ["off", "none", "archived"] {
        bed.policy(Some(&on), &[]);
        bed.settled().await;
        assert_ne!(bed.fake.settings(), before);
        assert_eq!(bed.state().restored_at, 0);
        match how {
            "off" => bed.policy(Some(&off), &[]),
            "none" => bed.policy(None, &[]),
            _ => {
                bed.revoked.send_replace(true);
            }
        }
        bed.until(how, |b| b.state().restored_at > 0).await;
        assert_eq!(bed.fake.settings(), before, "{how}");
        assert!(!bed.state().automation);
    }
    assert!(bed.store().policy().is_none(), "archived, it has none");

    // It is tried again when it fails.
    bed.fake.fail_after(Some(0));
    bed.policy(Some(&on), &[]);
    bed.until("a problem", |b| !b.state().settings_problem.is_empty())
        .await;
}

#[tokio::test]
async fn a_policy_that_is_not_signed_is_refused() {
    let mut bed = Bed::new(some());
    let stranger = std::mem::replace(&mut bed.server, Key::generate().unwrap());
    let mut settings = bed.settings.clone();
    settings.rules[0].mode = Mode::DoNotDeploy;
    bed.policy(Some(&settings), &[]);
    let refused = |b: &Bed| {
        b.outbox.messages().into_iter().find_map(|m| match m.body {
            Some(agent_message::Body::CommandRefused(r)) => Some(r),
            _ => None,
        })
    };
    bed.until("refused", |b| refused(b).is_some()).await;
    let r = refused(&bed).unwrap();
    assert_eq!(r.purpose(), command_refused::Purpose::UpdatePolicy);
    assert_eq!(r.id, "1");
    assert_eq!(bed.state().policy_version, 0);
    drop(stranger);
}

#[tokio::test]
async fn elsewhere_it_says_that_it_cannot() {
    let mut bed = Bed::new(some());
    bed.stop().await;
    bed.system.updater = None;
    bed.outbox = Outbox::default();
    bed.start();
    bed.policy(Some(&bed.settings.clone()), &[]);
    bed.until("said", |b| b.state().policy_version == 1).await;
    let s = bed.state();
    assert!(!s.available && !s.automation);
    assert_eq!(*bed.patched.borrow(), Some(Patched::default()));
    let answer = bed.order("r1", What::InstallAll).await.unwrap();
    assert!(matches!(answer, Answer::Skipped(_)));
    assert!(bed.fake.settings().0.is_empty());
}
