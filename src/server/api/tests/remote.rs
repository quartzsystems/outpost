// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Remote desktop sessions: who may have one, what goes through, what is
//! refused, and how each ends.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::{
    Session, TestApp,
    bed::{Bed, Watch, company},
};
use model::Role;
use serde_json::{Value, json};
use sim::{
    Connection, Device, Machine,
    remote::{DeviceSide, Viewer, hello, ticket_in},
};
use sqlx::PgPool;
use wire::{
    CommandRefused, Message as _, command_refused,
    remote::{
        About, Codec, Ended, Happened, KeyFrameWanted, Notice, Side, ViewerHello, What,
        relay::Body, viewer_hello::Who,
    },
};

const SOON: Duration = Duration::from_secs(5);

impl Bed {
    /// One whose sessions give up after a moment.
    async fn hasty(pool: PgPool) -> Self {
        Self::with(TestApp::with_state(pool, |mut s| {
            s.remote = s.remote.with_limits(remote::Limits {
                ticket: Duration::from_secs(1),
                away: Duration::from_secs(1),
                restart: Duration::from_secs(5),
            });
            s
        }))
        .await
    }

    async fn online(&self, n: u32) -> (Device, Connection) {
        let device = Device::enroll(&self.server, &self.token().await, &Machine::windows(n))
            .await
            .unwrap();
        let connection = device.connect(signing::Role::Remote).await.unwrap();
        self.until(&device.id, "online", |v| {
            v["agents"]["remote"]["online"] == true
        })
        .await;
        (device, connection)
    }

    async fn start(&self, s: &Session, device: &str) -> (StatusCode, Value) {
        let uri = format!("/api/v1/remote/devices/{device}/sessions");
        let res = self.app.send(Method::POST, &uri, None, s).await;
        (res.status, res.json())
    }

    async fn code(&self, s: &Session, device: &str) -> Value {
        let (status, problem) = self.start(s, device).await;
        assert_eq!(status, StatusCode::CONFLICT, "{problem}");
        problem["code"].clone()
    }

    async fn end(&self, s: &Session, id: &str) -> StatusCode {
        let uri = format!("/api/v1/remote/sessions/{id}");
        self.app.send(Method::DELETE, &uri, None, s).await.status
    }

    /// The device's sessions once the latest has ended.
    async fn sessions(&self, device: &str) -> Vec<Value> {
        for _ in 0..400 {
            let uri = format!("/api/v1/remote/devices/{device}/sessions");
            let (status, list) = self.app.get_as(&uri, &self.admin).await;
            assert_eq!(status, StatusCode::OK, "{list}");
            let items = list["items"].as_array().unwrap().clone();
            if items.iter().all(|i| !i["ended_at"].is_null()) {
                return items;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("a session does not end");
    }

    async fn reason(&self, device: &str) -> String {
        let sessions = self.sessions(device).await;
        sessions[0]["end_reason"].as_str().unwrap().to_owned()
    }

    /// A session both sides of which are joined.
    async fn joined(&self, device: &Device, c: &mut Connection) -> (Viewer, DeviceSide) {
        let (status, new) = self.start(&self.admin, &device.id).await;
        assert_eq!(status, StatusCode::CREATED, "{new}");
        let ticket = ticket_in(new["link"].as_str().unwrap());
        let mut viewer = Viewer::open(&self.server, ticket).await.unwrap();
        let order = c.next_order(SOON).await.unwrap();
        let mut side = device.join(order).await.unwrap();
        let (v, d) = tokio::join!(viewer.joined(), side.link.joined());
        assert_eq!(v.unwrap(), d.unwrap());
        (viewer, side)
    }

    async fn refusals(&self) -> Vec<String> {
        sqlx::query_scalar(
            "select detail->>'reason' from audit_log
             where action in ('remote.ticket_refused', 'device.command_refused') order by at, id",
        )
        .fetch_all(&self.app.pool)
        .await
        .unwrap()
    }
}

/// Something from the device and something from the viewer arrive.
async fn talk(viewer: &mut Viewer, side: &mut DeviceSide, text: &str) {
    let notice = Notice {
        text: text.to_owned(),
    };
    side.link.seal(&notice).await.unwrap();
    let got = viewer.link.opened().await.unwrap();
    assert_eq!(Notice::decode(&*got).unwrap(), notice);
    let wanted = KeyFrameWanted { display: 7 };
    viewer.link.seal(&wanted).await.unwrap();
    let got = side.link.opened().await.unwrap();
    assert_eq!(KeyFrameWanted::decode(&*got).unwrap(), wanted);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_session_from_the_click_to_its_record(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let (device, mut c) = bed.online(1).await;
    let mut watch = Watch::open(&bed.app, &bed.admin).await;
    let (status, new) = bed.start(&bed.admin, &device.id).await;
    assert_eq!(status, StatusCode::CREATED, "{new}");
    let link = new["link"].as_str().unwrap();
    assert!(
        link.starts_with("outpost://session?server=outpost.example.com&ticket="),
        "{link}"
    );
    // Whoever starts another before a viewer came ends this one.
    let (status, new) = bed.start(&bed.admin, &device.id).await;
    assert_eq!(status, StatusCode::CREATED, "{new}");
    let ticket = ticket_in(new["link"].as_str().unwrap());
    let mut viewer = Viewer::open(&bed.server, ticket).await.unwrap();
    assert_eq!(viewer.welcome.device_id, device.id);
    // Good once.
    let again = Viewer::open(&bed.server, ticket).await.err().unwrap();
    assert!(again.to_string().contains("used before"), "{again}");

    let mut side = device
        .join(c.next_order(SOON).await.unwrap())
        .await
        .unwrap();
    side.link
        .say(About {
            codec: Codec::Tiles.into(),
            encoder: "a test".into(),
            capture: "a pattern".into(),
            lacks_h264: Side::Device.into(),
        })
        .await
        .unwrap();
    let (v, d) = tokio::join!(viewer.joined(), side.link.joined());
    assert_eq!((v.unwrap(), d.unwrap()), (1, 1));
    // Each may only say what it does itself.
    for what in [What::BlankScreens, What::SuspendInput, What::Unspecified] {
        let (what, on) = (what.into(), Some(true));
        side.link
            .say(Happened {
                what,
                on,
                ..Happened::default()
            })
            .await
            .unwrap();
    }
    talk(&mut viewer, &mut side, "hello").await;
    let shown = watch.next_of("remote_session").await;
    assert_eq!(shown["device_id"], json!(device.id));
    assert_eq!(shown["remote_user"]["session_id"], new["id"]);
    assert_eq!(shown["remote_user"]["user_name"], "Test User");
    assert_eq!(
        bed.view(&device.id).await["remote_user"],
        shown["remote_user"]
    );
    assert_eq!(bed.code(&bed.admin, &device.id).await, "in_use");

    let reason = "the viewer was closed".to_owned();
    viewer
        .link
        .say(Ended {
            reason,
            by_person: false,
        })
        .await
        .unwrap();
    assert_eq!(
        side.link.ended(SOON).await.unwrap(),
        "the viewer was closed"
    );
    assert_eq!(
        watch.next_of("remote_session").await["remote_user"],
        Value::Null
    );
    let sessions = bed.sessions(&device.id).await;
    assert_eq!(sessions.len(), 2);
    assert_eq!(sessions[1]["end_reason"], "the user started another");
    assert!(sessions[1]["started_at"].is_null());
    let s = &sessions[0];
    assert_eq!(s["end_reason"], "the viewer was closed");
    assert_eq!(
        (&s["encoder"], &s["capture"], &s["path"], &s["codec"]),
        (
            &json!("a test"),
            &json!("a pattern"),
            &json!("relay"),
            &json!("tiles")
        )
    );
    let uri = format!("/api/v1/remote/sessions/{}", s["id"].as_str().unwrap());
    let one = bed
        .app
        .send(Method::GET, &uri, None, &bed.admin)
        .await
        .json();
    assert_eq!(one["end_reason"], s["end_reason"]);
    let events = one["events"].as_array().unwrap();
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(
        (&events[0]["what"], &events[0]["on"]),
        (&json!("blank_screens"), &json!(true))
    );
    assert!(!s["started_at"].is_null() && s["user"]["name"] == "Test User");
    assert!(s["bytes_to_viewer"].as_i64().unwrap() > 20);
    assert!(s["bytes_to_device"].as_i64().unwrap() > 20);
    let actions = bed.actions().await;
    assert_eq!(actions.iter().filter(|a| *a == "remote.start").count(), 2);
    assert_eq!(bed.refusals().await, ["it was used before"]);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn only_who_may_has_one_and_with_what_can(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let other = company(&bed.app, &bed.admin, "Globex").await;
    let (device, mut c) = bed.online(1).await;
    let away = Device::enroll(&bed.server, &bed.token().await, &Machine::windows(2))
        .await
        .unwrap();
    let linux = bed.device(3).await;
    let acme = [bed.company.id.as_str()];
    let rae = bed.limited("rae@example.com", Role::ReadOnly, &acme).await;
    let sam = bed
        .limited("sam@example.com", Role::Technician, &acme)
        .await;
    let tess = bed
        .limited("tess@example.com", Role::Technician, &[&other.id])
        .await;
    assert_eq!(bed.start(&rae, &device.id).await.0, StatusCode::FORBIDDEN);
    assert_eq!(bed.start(&tess, &device.id).await.0, StatusCode::NOT_FOUND);
    assert_eq!(bed.code(&sam, &away.id).await, "offline");
    assert_eq!(bed.code(&sam, &linux.id).await, "not_possible");

    let (viewer, _side) = bed.joined(&device, &mut c).await;
    let id = viewer.welcome.session_id.clone();
    let one = format!("/api/v1/remote/sessions/{id}");
    assert_eq!(bed.app.get_as(&one, &rae).await.0, StatusCode::OK);
    assert_eq!(bed.app.get_as(&one, &tess).await.0, StatusCode::NOT_FOUND);
    let list = format!("/api/v1/remote/devices/{}/sessions", device.id);
    assert_eq!(bed.app.get_as(&list, &tess).await.0, StatusCode::NOT_FOUND);
    assert_eq!(bed.end(&rae, &id).await, StatusCode::FORBIDDEN);
    assert_eq!(bed.end(&tess, &id).await, StatusCode::NOT_FOUND);
    // Somebody else's, but they have the right.
    assert_eq!(bed.end(&sam, &id).await, StatusCode::NO_CONTENT);
    assert_eq!(bed.reason(&device.id).await, "ended by Test User");
    assert!(bed.actions().await.contains(&"remote.end".to_owned()));
    assert_eq!(bed.end(&sam, &id).await, StatusCode::NO_CONTENT);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_side_that_comes_back_in_time_goes_on(pool: PgPool) {
    let bed = Bed::hasty(pool).await;
    let (device, mut c) = bed.online(1).await;
    let (viewer, mut side) = bed.joined(&device, &mut c).await;
    // The viewer is lost and comes back.
    let mut viewer = viewer.resume(&bed.server).await.unwrap();
    let (v, d) = tokio::join!(viewer.joined(), side.link.joined());
    assert_eq!((v.unwrap(), d.unwrap()), (2, 2));
    talk(&mut viewer, &mut side, "again").await;
    // So does the device.
    let mut side = device.rejoin(side).await.unwrap();
    let (v, d) = tokio::join!(viewer.joined(), side.link.joined());
    assert_eq!((v.unwrap(), d.unwrap()), (3, 3));
    talk(&mut viewer, &mut side, "and again").await;
    // Not in time.
    drop(side);
    let reason = viewer.link.ended(SOON).await.unwrap();
    assert_eq!(reason, "the device was gone for 30 seconds");
    assert_eq!(bed.reason(&device.id).await, reason);
    let late = viewer.resume(&bed.server).await.err().unwrap();
    assert_eq!(late.to_string(), "The session has ended.");

    let (viewer, mut side) = bed.joined(&device, &mut c).await;
    drop(viewer);
    let reason = side.link.ended(SOON).await.unwrap();
    assert_eq!(reason, "the viewer was gone for 30 seconds");
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn what_ends_it_from_the_server(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let (device, mut c) = bed.online(1).await;
    // The policy turns Remote Access off.
    let (mut viewer, _side) = bed.joined(&device, &mut c).await;
    let view = bed.view(&device.id).await;
    let policy = view["policy"]["id"].as_str().unwrap().to_owned();
    set_remote_access(&bed, &policy, false).await;
    let reason = viewer.link.ended(Duration::from_secs(8)).await.unwrap();
    assert!(reason.contains("has Remote Access off"), "{reason}");
    assert_eq!(bed.code(&bed.admin, &device.id).await, "remote_access_off");
    set_remote_access(&bed, &policy, true).await;

    // The user loses the right, though not the session at the browser.
    let sam = bed
        .limited("sam@example.com", Role::Technician, &[&bed.company.id])
        .await;
    let (status, new) = bed.start(&sam, &device.id).await;
    assert_eq!(status, StatusCode::CREATED, "{new}");
    let ticket = ticket_in(new["link"].as_str().unwrap());
    let mut viewer = Viewer::open(&bed.server, ticket).await.unwrap();
    sqlx::query("update users set role = 'read_only' where email = 'sam@example.com'")
        .execute(&bed.app.pool)
        .await
        .unwrap();
    let reason = viewer.link.ended(Duration::from_secs(8)).await.unwrap();
    assert!(reason.contains("may not use remote desktop"), "{reason}");
    c.next_order(SOON).await.unwrap();

    // The device is archived.
    let (mut viewer, _side) = bed.joined(&device, &mut c).await;
    let uri = format!("/devices/{}/archive", device.id);
    bed.ok(Method::POST, &uri, None).await;
    let reason = viewer.link.ended(SOON).await.unwrap();
    assert_eq!(reason, "the device was archived");
}

async fn set_remote_access(bed: &Bed, policy: &str, on: bool) {
    let uri = format!("/policies/{policy}");
    let policy = bed.ok(Method::GET, &uri, None).await;
    let mut body = json!({ "remote_access": on });
    for key in [
        "name",
        "description",
        "monitoring",
        "kind",
        "scripts",
        "terminal",
    ] {
        body[key] = policy[key].clone();
    }
    bed.ok(Method::PUT, &uri, Some(body)).await;
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn what_is_not_as_it_should_be_is_refused(pool: PgPool) {
    let bed = Bed::hasty(pool).await;
    let (device, mut c) = bed.online(1).await;
    let (other, _other) = bed.online(2).await;

    // An expired ticket.
    let (_, new) = bed.start(&bed.admin, &device.id).await;
    let ticket = ticket_in(new["link"].as_str().unwrap());
    assert_eq!(bed.reason(&device.id).await, "the viewer did not connect");
    tokio::time::sleep(Duration::from_millis(100)).await;
    let late = Viewer::open(&bed.server, ticket).await.err().unwrap();
    assert!(late.to_string().contains("it has expired"), "{late}");
    let odd = Viewer::open(&bed.server, "made-up").await.err().unwrap();
    assert!(odd.to_string().contains("not one of this server's"));

    // An order is for one device, as the server signed it.
    let (status, new) = bed.start(&bed.admin, &device.id).await;
    assert_eq!(status, StatusCode::CREATED, "{new}");
    let ticket = ticket_in(new["link"].as_str().unwrap());
    let mut viewer = Viewer::open(&bed.server, ticket).await.unwrap();
    let order = c.next_order(SOON).await.unwrap();
    assert!(other.verify_order(&order).is_err());
    let mut changed = order.clone();
    changed.order[5] ^= 1;
    assert!(device.verify_order(&changed).is_err());
    // A device that has been given one of another's gets nowhere with it.
    let mut stray = other.present(order.clone()).await.unwrap();
    assert_eq!(stray.ended(SOON).await.unwrap(), "the session has ended");
    c.send(CommandRefused {
        purpose: command_refused::Purpose::RemoteSession.into(),
        id: order.session_id.clone(),
        reason: "the signature is wrong".into(),
    })
    .await
    .unwrap();
    let reason = "the device refused it: the signature is wrong";
    assert_eq!(viewer.link.ended(SOON).await.unwrap(), reason);
    assert_eq!(bed.reason(&device.id).await, reason);

    // A key that is not signed by the device's own.
    let (_, new) = bed.start(&bed.admin, &device.id).await;
    let ticket = ticket_in(new["link"].as_str().unwrap());
    let mut viewer = Viewer::open(&bed.server, ticket).await.unwrap();
    let order = c.next_order(SOON).await.unwrap();
    let mut link = device.present(order.clone()).await.unwrap();
    link.say(wire::remote::DeviceKey {
        key: vec![9; 32],
        signature: other.key.sign(b"something").to_vec(),
    })
    .await
    .unwrap();
    let reason = "the device's key for the session was not its own";
    assert_eq!(viewer.link.ended(SOON).await.unwrap(), reason);
    assert_eq!(bed.reason(&device.id).await, reason);

    // A frame that was changed on the way does not open; whoever it was for
    // says so.
    let (mut viewer, mut side) = bed.joined(&device, &mut c).await;
    let notice = Notice {
        text: "hello".into(),
    };
    let (sealer, _) = side.link.keys.as_mut().unwrap();
    let mut frame = sealer.seal(&notice).unwrap().to_vec();
    *frame.last_mut().unwrap() ^= 1;
    side.link.send_raw(frame).await.unwrap();
    let error = viewer.link.opened().await.unwrap_err().to_string();
    assert!(error.contains("did not arrive as it was sent"), "{error}");
    viewer
        .link
        .say(Ended {
            reason: error,
            by_person: false,
        })
        .await
        .unwrap();
    assert!(bed.reason(&device.id).await.contains("as it was sent"));
    assert_eq!(
        bed.refusals().await,
        ["it has expired", "the signature is wrong"]
    );
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn guessing_at_tickets_stops(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let mut refused = None;
    for n in 0..40 {
        let said = hello(
            &bed.server,
            ViewerHello {
                who: Some(Who::Ticket(format!("guess {n}"))),
                key: vec![1; 32],
                version: "0.1.0".into(),
                not_now: true,
                system: String::new(),
            },
        )
        .await;
        match said {
            Ok((_, Body::Ended(_))) => {}
            Ok(_) => panic!("let in"),
            Err(e) => {
                refused = Some((n, e.to_string()));
                break;
            }
        }
    }
    let (n, error) = refused.unwrap();
    assert!(n >= 30 && error.contains("429"), "{n} {error}");
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_slow_viewer_holds_the_device_back(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let (device, mut c) = bed.online(1).await;
    let (mut viewer, mut side) = bed.joined(&device, &mut c).await;
    // Nobody reads: what fits the connections' buffers goes out, no more.
    let notice = Notice {
        text: "x".repeat(32 << 10),
    };
    let mut sent = 0usize;
    while let Ok(done) =
        tokio::time::timeout(Duration::from_millis(500), side.link.seal(&notice)).await
    {
        done.unwrap();
        sent += 1;
        assert!(
            sent < 2000,
            "the server takes 64 MB for a viewer that reads nothing"
        );
    }
    // The device's standing connection is as quick as ever.
    c.send(wire::Heartbeat {}).await.unwrap();
    // All of it arrives, in order: every one opens.
    for _ in 0..sent {
        viewer.link.opened().await.unwrap();
    }
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_device_says_whether_its_screen_can_be_shown(pool: PgPool) {
    use wire::remote::{Ability, Can};
    use wire::remote_desktop::{Permission, State};

    let bed = Bed::new(pool).await;
    let (device, mut c) = bed.online(1).await;
    let one = format!("/api/v1/rmm/devices/{}", device.id);
    let desktop = async || {
        let (status, body) = bed.app.get_as(&one, &bed.admin).await;
        assert_eq!(status, StatusCode::OK);
        body["remote_desktop"].clone()
    };
    // Windows, whose older agents do not say it.
    assert_eq!(desktop().await["state"], "ready");
    let abilities = format!("/api/v1/remote/devices/{}/abilities", device.id);
    let (_, none) = bed.app.get_as(&abilities, &bed.admin).await;
    assert_eq!(none["items"], json!([]));

    c.send(wire::RemoteDesktop {
        state: State::NeedsPermission.into(),
        missing: vec![Permission::ScreenRecording.into()],
        reason: String::new(),
        abilities: vec![
            Ability::new(Can::SafeMode, Err("It has none.")),
            Ability::new(Can::Files, Ok::<_, String>(())),
        ],
    })
    .await
    .unwrap();
    let says = "Needs permission on the Mac: Screen Recording";
    let kept = async {
        while desktop().await["note"] != says {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(SOON, kept).await.unwrap();
    assert_eq!(desktop().await["can_begin"], false);
    assert_eq!(bed.code(&bed.admin, &device.id).await, "not_possible");
    let (_, all) = bed.app.get_as(&abilities, &bed.admin).await;
    assert_eq!(
        all["items"],
        json!([
            { "can": "safe_mode", "unavailable": "It has none." },
            { "can": "files", "unavailable": null },
        ])
    );
}
