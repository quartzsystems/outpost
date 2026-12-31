// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Whoever is at a device is asked before a session, by its Communicator
//! policy, and told while it lasts: the server, the real agent with a test
//! pattern for a screen, and a viewer without a window.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;
#[path = "common/remote.rs"]
mod remote_bed;

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};

use axum::http::{Method, StatusCode};
use client::{Command, Event, Options, State, headless};
use common::bed::package;
use input::Recorder;
use outpost_remote_agent::{Desk, Held, OnPanel, Pretend, PretendSession};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::{sync::mpsc, task::JoinHandle, time::Instant};
use wire::remote::{
    KeyChanged, ListFolder, LogonSession, ScreenshotWanted, SecureAttention, SendCredentials,
    SetSwitch, StartStream, StoreCredentials, Switch, TimeAsked, TypeText,
};

use remote_bed::{LIMIT, Real};

const WAITS: &str = "Waiting for the person at the device to allow this";
const NO: &str = "The person at the device said no";
/// A question takes no answer sooner than people can have read it.
const READ: Duration = Duration::from_millis(500);

/// The device's Communicator policy is this from now on.
async fn says(real: &Real, over: Value) {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let name = format!("Asks {}", COUNT.fetch_add(1, Ordering::Relaxed));
    let mut sessions = json!({
        "ask": "always", "wait_seconds": 10, "unanswered": "deny", "message": "Please save.",
        "notify_start": false, "show_who": true, "banner": false, "may_end": false,
        "notify_end": false,
    });
    for (key, value) in over.as_object().unwrap() {
        sessions[key] = value.clone();
    }
    let policy = json!({
        "name": name, "description": "", "kind": "communicator",
        "tray": {
            "show": false, "name": "{company} Help", "about": true, "contact": false,
            "contact_text": "", "session_status": true, "links": [],
        },
        "sessions": sessions,
    });
    let made = real.bed.ok(Method::POST, "/policies", Some(policy)).await;
    let mut body = package(&name, [None; 3]);
    body["communicator_policy_id"] = made["id"].clone();
    let made = real.bed.ok(Method::POST, "/packages", Some(body)).await;
    let site = &*real.bed.company.site;
    real.bed.assign(&[site], made["id"].as_str()).await;
    // The agent says soon after it has connected that it can ask.
    for _ in 0..400 {
        if can_ask(real).await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the agent does not say that it can ask");
}

async fn can_ask(real: &Real) -> bool {
    let uri = format!("/api/v1/remote/devices/{}/abilities", real.device);
    let (_, all) = real.bed.app.get_as(&uri, &real.bed.admin).await;
    let mut all = all["items"].as_array().unwrap().iter();
    all.any(|a| a["can"] == "ask_permission" && a["unavailable"].is_null())
}

/// What a viewer got of the device.
#[derive(Default)]
struct Got {
    pictures: u64,
    waits: Vec<String>,
    notices: Vec<String>,
    /// Anything else that is the device's to give.
    others: Vec<String>,
    joined: bool,
}

fn name_of(event: &Event) -> String {
    format!("{event:?}").chars().take(80).collect()
}

struct Viewer {
    say: mpsc::UnboundedSender<Command>,
    got: Arc<Mutex<Got>>,
    task: JoinHandle<headless::Report>,
}

impl Viewer {
    fn new(options: Options) -> Self {
        let (say, commands) = mpsc::unbounded_channel();
        let got = Arc::new(Mutex::new(Got::default()));
        let (theirs, gets) = (say.clone(), got.clone());
        let task = tokio::spawn(async move {
            let watch = |event: &Event| {
                let mut got = gets.lock().unwrap();
                match event {
                    Event::Picture(_) => got.pictures += 1,
                    Event::NoPicture(why, true) => got.waits.push(why.clone()),
                    Event::Notice(text) => got.notices.push(text.clone()),
                    Event::State(State::Joined) => got.joined = true,
                    // The server's own words, which the device has no part in.
                    Event::Device(_)
                    | Event::State(_)
                    | Event::MayRestart(_)
                    | Event::RoundTrip(_) => {}
                    other => got.others.push(name_of(other)),
                }
            };
            headless::view_with(options, u64::MAX, 6 * LIMIT, theirs, commands, watch).await
        });
        Self { say, got, task }
    }

    fn tell(&self, message: impl Into<wire::remote::ViewerMessage>) {
        let _ = self.say.send(Command::Say(message.into()));
    }

    async fn until(&self, what: &str, ok: impl Fn(&Got) -> bool) {
        let until = Instant::now() + LIMIT;
        while !ok(&self.got.lock().unwrap()) {
            assert!(Instant::now() < until, "{what}");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    async fn sees_more(&self) {
        let seen = self.got.lock().unwrap().pictures;
        self.until("it sees the screen", |g| g.pictures > seen + 5)
            .await;
    }

    async fn ended(self) -> String {
        let report = tokio::time::timeout(LIMIT, self.task).await;
        report.unwrap().unwrap().ended
    }
}

/// The small window on this device with such a text, once it is there.
async fn panel(held: &Held, text: &str) -> OnPanel {
    let until = Instant::now() + LIMIT;
    loop {
        let has = |p: &&OnPanel| p.card.lines.iter().any(|l| l.contains(text));
        let found = held.get().panels.iter().find(has).cloned();
        if let Some(found) = found {
            return found;
        }
        assert!(Instant::now() < until, "nothing says {text:?}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

const QUESTION: &str = "would like to see and control this screen";

async fn answers(held: &Held, button: usize) {
    let question = panel(held, QUESTION).await;
    tokio::time::sleep(READ).await;
    question.press(button);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn nothing_leaves_the_device_before_somebody_allows_it(pool: PgPool) {
    let real = Real::new(pool).await;
    says(&real, json!({ "message": "Please save." })).await;
    real.stage.has_files_in(real.dir.path());
    let viewer = Viewer::new(real.start(&real.bed.server).await);
    let question = panel(&real.held, QUESTION).await;
    assert_eq!(question.card.title, "Acme Help");
    let lines = format!("Test User {QUESTION}.");
    assert_eq!(question.card.lines, [&*lines, "Please save."]);
    assert_eq!(question.card.buttons, ["Allow", "Deny"]);
    assert_eq!(question.card.left.as_ref().unwrap().0, "Denied in");
    viewer
        .until("it is told to wait", |g| g.joined && !g.waits.is_empty())
        .await;
    assert_eq!(viewer.got.lock().unwrap().waits[0], WAITS);

    // One that does not care about that, and asks for everything there is.
    let before = Instant::now();
    while before.elapsed() < Duration::from_secs(2) {
        let _ = viewer.say.send(Command::Show(StartStream {
            all: true,
            ..StartStream::default()
        }));
        for down in [true, false] {
            viewer.tell(KeyChanged {
                display: 1,
                scan_code: 0x1e,
                extended: false,
                down,
                tag: None,
            });
        }
        viewer.tell(TypeText {
            text: "secret".into(),
        });
        for switch in [
            Switch::StayAwake,
            Switch::BlankScreens,
            Switch::BlockInput,
            Switch::Sound,
            Switch::ShareClipboard,
            Switch::Printing,
        ] {
            viewer.tell(SetSwitch {
                switch: switch.into(),
                on: true,
            });
        }
        viewer.tell(ScreenshotWanted {
            display: 1,
            number: 1,
        });
        viewer.tell(ListFolder {
            request: 1,
            path: String::new(),
            start: true,
        });
        viewer.tell(StoreCredentials {
            user: "me".into(),
            password: "secret".into(),
            domain: String::new(),
        });
        viewer.tell(SendCredentials {});
        viewer.tell(SecureAttention {});
        viewer.tell(TimeAsked { asked_us: 1 });
        let _ = viewer.say.send(Command::Restart(false));
        let _ = viewer.say.send(Command::Copy("copied".into()));
        real.clipboard.copy("theirs");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    {
        let got = viewer.got.lock().unwrap();
        assert_eq!(got.pictures, 0);
        assert_eq!(got.others, [""; 0]);
        let held = real.held.get();
        assert!(!held.awake && held.cover.is_none());
        assert!(real.input.acts().is_empty());
        assert!(!real.input.is_blocked());
        assert!(real.stage.restarts().asked.is_empty());
        assert!(!real.stage.paper().is_there);
    }
    assert_eq!(real.events().await, [""; 0]);
    let session = real.session().await;
    assert!(session["asked_at"].is_string() && session["answer"].is_null());
    assert_eq!(session["asked_person"], "anna");

    question.press(0);
    viewer.sees_more().await;
    assert!(!viewer.got.lock().unwrap().others.is_empty());
    // What it had said before is as if it had not.
    assert!(!real.held.get().awake && real.input.acts().is_empty());
    viewer.tell(KeyChanged {
        display: 1,
        scan_code: 0x1e,
        extended: false,
        down: true,
        tag: None,
    });
    let until = Instant::now() + LIMIT;
    while real.input.acts().is_empty() {
        assert!(Instant::now() < until, "now it may act");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(real.held.get().panels.is_empty(), "the question is gone");
    viewer.say.send(Command::End("done".into())).unwrap();
    assert_eq!(viewer.ended().await, "done");
    assert_eq!(real.reason().await, "done");
    let session = real.session().await;
    assert_eq!(session["answer"], "allowed");
    assert!(session["answered_at"].is_string());
    assert_eq!(session["ended_by_person"], false);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_no_ends_it_and_is_a_record(pool: PgPool) {
    let real = Real::new(pool).await;
    says(&real, json!({ "show_who": false, "notify_end": true })).await;
    let viewer = Viewer::new(real.start(&real.bed.server).await);
    let question = panel(&real.held, QUESTION).await;
    assert!(question.card.lines[0].starts_with("A technician would"));
    answers(&real.held, 1).await;
    assert_eq!(real.reason().await, NO);
    let got = viewer.got.clone();
    assert_eq!(viewer.ended().await, NO);
    assert_eq!(got.lock().unwrap().pictures, 0);
    let session = real.session().await;
    assert_eq!(session["answer"], "denied");
    assert_eq!(session["asked_person"], "anna");
    assert_eq!(session["ended_by_person"], false);
    // There was none to say that it is over.
    assert!(real.held.get().panels.is_empty());
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn without_an_answer_it_is_denied(pool: PgPool) {
    let real = Real::new(pool).await;
    says(&real, json!({})).await;
    let viewer = Viewer::new(real.start(&real.bed.server).await);
    panel(&real.held, QUESTION).await;
    let began = Instant::now();
    // Asking anew does not give it more time.
    real.stage.kill_helper();
    let ended = viewer.ended().await;
    assert_eq!(ended, "Nobody at the device answered");
    assert!((8..13).contains(&began.elapsed().as_secs()));
    assert_eq!(real.reason().await, ended);
    assert_eq!(real.session().await["answer"], "unanswered");
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn without_an_answer_it_begins_where_the_policy_says_so(pool: PgPool) {
    let real = Real::new(pool).await;
    says(&real, json!({ "unanswered": "allow" })).await;
    let viewer = Viewer::new(real.start(&real.bed.server).await);
    let question = panel(&real.held, QUESTION).await;
    assert_eq!(question.card.left.as_ref().unwrap().0, "Allowed in");
    viewer.sees_more().await;
    let session = real.session().await;
    assert_eq!(session["answer"], "unanswered");
    assert!(session["ended_at"].is_null());
}

/// At the login screen, on a locked screen and with somebody there.
#[sqlx::test(migrator = "db::MIGRATOR")]
async fn who_is_asked_follows_from_the_policy(pool: PgPool) {
    let real = Real::new(pool).await;
    for (ask, user, is_locked, asks) in [
        ("never", "anna", false, false),
        ("never", "", false, false),
        ("signed_in", "anna", false, true),
        ("signed_in", "anna", true, false),
        ("signed_in", "", false, false),
        ("always", "anna", true, true),
        ("always", "", false, true),
    ] {
        says(&real, json!({ "ask": ask })).await;
        if let Some(there) = real.stage.all().first_mut() {
            there.about.user = user.into();
            there.is_locked = is_locked;
        }
        let what = format!("{ask}, {user:?}, locked: {is_locked}");
        let viewer = Viewer::new(real.start(&real.bed.server).await);
        if asks {
            answers(&real.held, 0).await;
        }
        viewer.sees_more().await;
        let session = real.session().await;
        assert_eq!(session["asked_at"].is_string(), asks, "{what}");
        assert_eq!(viewer.got.lock().unwrap().waits.is_empty(), !asks, "{what}");
        viewer.say.send(Command::End("done".into())).unwrap();
        viewer.ended().await;
        real.reason().await;
    }
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn the_banner_stays_and_ends_the_session_where_it_may(pool: PgPool) {
    let (real, desk) = Real::with_displays(pool, &[(320, 180)]).await;
    let all = json!({
        "ask": "never", "banner": true, "may_end": true, "notify_start": true, "notify_end": true,
    });
    says(&real, all).await;
    let viewer = Viewer::new(real.start(&real.bed.server).await);
    let banner = panel(&real.held, "Test User is connected").await;
    assert_eq!(banner.card.buttons, ["End Session"]);
    panel(&real.held, "Test User is connected to this device.").await;
    viewer.sees_more().await;
    // Another monitor, and a helper that is gone.
    *desk.displays() = Desk::of(&[(400, 240), (320, 180)]).displays().clone();
    viewer.sees_more().await;
    let shown = |held: &Held| {
        let held = held.get();
        let bars = held.panels.iter().filter(|p| p.card.is_bar);
        bars.count()
    };
    assert_eq!(shown(&real.held), 1);
    real.stage.kill_helper();
    let until = Instant::now() + LIMIT;
    while shown(&real.held) > 0 {
        assert!(Instant::now() < until);
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    let banner = panel(&real.held, "Test User is connected").await;
    viewer.sees_more().await;
    // While the screens are covered it is under what covers them.
    viewer.tell(SetSwitch {
        switch: Switch::BlankScreens.into(),
        on: true,
    });
    let until = Instant::now() + LIMIT;
    while !real.held.get().panels.iter().any(|p| p.rests) {
        assert!(Instant::now() < until, "it is on top of the cover");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    banner.press(0);
    let why = "The person at the device ended the session";
    assert_eq!(viewer.ended().await, why);
    assert_eq!(real.reason().await, why);
    assert_eq!(real.session().await["ended_by_person"], true);
    panel(&real.held, "Test User is not connected any more.").await;
    assert_eq!(shown(&real.held), 0);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn after_a_restart_it_is_not_asked_again(pool: PgPool) {
    let real = Real::new(pool).await;
    says(&real, json!({})).await;
    let viewer = Viewer::new(real.start(&real.bed.server).await);
    answers(&real.held, 0).await;
    viewer.sees_more().await;
    viewer.say.send(Command::Restart(false)).unwrap();
    let until = Instant::now() + LIMIT;
    while real.stage.restarts().asked.is_empty() {
        assert!(Instant::now() < until);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(real.is_waited_for(true).await);
    real.goes_down().await;
    real.comes_up().await;
    viewer.sees_more().await;
    assert_eq!(viewer.got.lock().unwrap().waits.len(), 1);
    viewer.say.send(Command::End("done".into())).unwrap();
    viewer.ended().await;
    real.reason().await;
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn somebody_elses_logon_session_is_theirs_to_allow(pool: PgPool) {
    let real = Real::new(pool).await;
    says(&real, json!({ "ask": "signed_in" })).await;
    let (theirs, input) = (Held::default(), Recorder::default());
    real.stage.all().push(PretendSession {
        about: LogonSession {
            id: 2,
            user: "ben".into(),
            console: false,
            active: true,
            unavailable: String::new(),
        },
        is_locked: false,
        kit: Arc::new(Pretend {
            desk: Desk::of(&[(400, 200)]),
            held: theirs.clone(),
            input: input.clone(),
            ..Pretend::default()
        }),
    });
    let viewer = Viewer::new(real.start(&real.bed.server).await);
    answers(&real.held, 0).await;
    viewer.sees_more().await;
    let choose = |id| {
        let start = StartStream {
            windows_session: id,
            ..StartStream::default()
        };
        viewer.say.send(Command::Show(start)).unwrap();
    };
    choose(2);
    panel(&theirs, QUESTION).await;
    viewer.until("it waits again", |g| g.waits.len() > 1).await;
    viewer.tell(KeyChanged {
        display: 1,
        scan_code: 0x1e,
        extended: false,
        down: true,
        tag: None,
    });
    answers(&theirs, 1).await;
    // They do not want it: back to the one that was allowed.
    viewer
        .until("it is told", |g| {
            g.notices
                .iter()
                .any(|n| n.contains("nobody there allowed it"))
        })
        .await;
    viewer.sees_more().await;
    assert!(input.acts().is_empty() && theirs.get().panels.is_empty());
    choose(2);
    answers(&theirs, 0).await;
    viewer.sees_more().await;
    let session = real.session().await;
    let events = session["events"].as_array().unwrap();
    let asked = events.iter().filter(|e| e["what"] == "permission");
    assert_eq!(asked.map(|e| &e["on"]).collect::<Vec<_>>(), [false, true]);
    assert_eq!(session["asked_person"], "anna");
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn an_agent_that_cannot_ask_gets_no_session(pool: PgPool) {
    let real = Real::new(pool).await;
    says(&real, json!({})).await;
    let forget = "update remote_desktops set abilities = '[]'";
    sqlx::query(forget)
        .execute(&real.bed.app.pool)
        .await
        .unwrap();
    let uri = format!("/api/v1/remote/devices/{}/sessions", real.device);
    let admin = &real.bed.admin;
    let res = real.bed.app.send(Method::POST, &uri, None, admin).await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    let problem = res.json();
    assert_eq!(problem["code"], "needs_newer_agent");
    let why = "Needs a newer agent to ask for permission.";
    assert_eq!(problem["detail"], why);
    let begun: i64 = sqlx::query_scalar("select count(*) from remote_sessions")
        .fetch_one(&real.bed.app.pool)
        .await
        .unwrap();
    assert_eq!(begun, 0);
}
