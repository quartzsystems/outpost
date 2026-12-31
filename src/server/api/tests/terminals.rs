// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Terminals: bytes both ways, who may have one, and how each ends.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::{
    Session,
    bed::{Bed, company},
};
use futures_util::{SinkExt, StreamExt};
use model::Role;
use serde_json::{Value, json};
use sim::{Connection, Device};
use sqlx::PgPool;
use tokio::net::TcpStream;
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{self, Message, client::IntoClientRequest},
};
use wire::{TerminalData, TerminalEnd, TerminalTicket, server_message::Body};

const SOON: Duration = Duration::from_secs(5);

/// A browser's side of a terminal.
struct Browser {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    position: u64,
}

impl Browser {
    async fn open(bed: &Bed, s: &Session, address: &str) -> Result<Self, u16> {
        let mut browser = Self::connect(bed, s, address).await?;
        let first = browser.control().await;
        assert_eq!(first["type"], "attached");
        browser.position = first["position"].as_u64().unwrap();
        Ok(browser)
    }

    async fn connect(bed: &Bed, s: &Session, address: &str) -> Result<Self, u16> {
        let url = bed.server.replacen("http://", "ws://", 1) + address;
        let mut request = url.into_client_request().unwrap();
        request
            .headers_mut()
            .insert("cookie", s.cookie.parse().unwrap());
        match connect_async(request).await {
            Ok((socket, _)) => Ok(Self {
                socket,
                position: 0,
            }),
            Err(tungstenite::Error::Http(res)) => Err(res.status().as_u16()),
            Err(e) => panic!("{e}"),
        }
    }

    async fn next(&mut self, limit: Duration) -> Option<Message> {
        match tokio::time::timeout(limit, self.socket.next()).await {
            Ok(Some(Ok(message))) => Some(message),
            Ok(None | Some(Err(_))) => Some(Message::Close(None)),
            Err(_) => None,
        }
    }

    /// The next text message.
    async fn control(&mut self) -> Value {
        loop {
            match self.next(SOON).await.expect("a message") {
                Message::Text(text) => return serde_json::from_str(&text).unwrap(),
                Message::Close(_) => panic!("closed"),
                _ => {}
            }
        }
    }

    /// Why it ended.
    async fn ended(&mut self, limit: Duration) -> String {
        loop {
            match self.next(limit).await.expect("an end") {
                Message::Text(text) => {
                    let value: Value = serde_json::from_str(&text).unwrap();
                    if value["type"] == "ended" {
                        return value["reason"].as_str().unwrap().to_owned();
                    }
                }
                Message::Close(_) => panic!("closed without a reason"),
                _ => {}
            }
        }
    }

    async fn say(&mut self, control: Value) {
        let text = Message::Text(control.to_string().into());
        self.socket.send(text).await.unwrap();
    }

    async fn type_in(&mut self, data: &[u8]) {
        let data = Message::Binary(data.to_vec().into());
        self.socket.send(data).await.unwrap();
    }

    /// Everything that is shown until nothing more comes, not drawn yet.
    async fn shown(&mut self, quiet: Duration) -> Vec<u8> {
        let mut shown = Vec::new();
        while let Some(message) = self.next(quiet).await {
            match message {
                Message::Binary(data) => shown.extend_from_slice(&data),
                Message::Close(_) => break,
                _ => {}
            }
        }
        self.position += shown.len() as u64;
        shown
    }

    async fn drawn(&mut self) {
        let position = self.position;
        self.say(json!({ "type": "drawn", "position": position }))
            .await;
    }
}

impl Bed {
    async fn online(&self, n: u32) -> (Device, Connection) {
        let device = self.device(n).await;
        let connection = device.connect_ready().await.unwrap();
        self.until(&device.id, "online", |v| {
            v["agents"]["rmm"]["online"] == true
        })
        .await;
        (device, connection)
    }

    async fn post(&self, s: &Session, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let uri = format!("/api/v1/rmm{uri}");
        let res = self.app.send(Method::POST, &uri, body, s).await;
        (res.status, res.json())
    }

    async fn terminal(&self, s: &Session, device: &str) -> (StatusCode, Value) {
        let body = json!({ "columns": 100, "rows": 30 });
        self.post(s, &format!("/devices/{device}/terminal"), Some(body))
            .await
    }

    /// The device's sessions once the latest has ended.
    async fn sessions(&self, device: &str) -> Vec<Value> {
        for _ in 0..200 {
            let uri = format!("/devices/{device}/terminal-sessions");
            let list = self.ok(Method::GET, &uri, None).await;
            let items = list["items"].as_array().unwrap().clone();
            if items.iter().all(|i| !i["ended_at"].is_null()) {
                return items;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("a terminal does not end");
    }
}

async fn ticket(c: &mut Connection) -> TerminalTicket {
    loop {
        if let Body::OpenTerminal(o) = c.next_within(SOON).await.unwrap() {
            return o.ticket.unwrap();
        }
    }
}

/// What the device is sent next that is no heartbeat.
async fn told(c: &mut Connection) -> Body {
    loop {
        match c.next_within(SOON).await.unwrap() {
            Body::Heartbeat(_) => {}
            body => return body,
        }
    }
}

fn address(answer: &Value) -> &str {
    answer["address"].as_str().unwrap()
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn bytes_go_both_ways_and_a_lost_browser_comes_back(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let (device, mut c) = bed.online(1).await;
    let (status, opened) = bed.terminal(&bed.admin, &device.id).await;
    assert_eq!(status, StatusCode::CREATED, "{opened}");
    assert_eq!(opened["shell"], "login_shell");
    let ticket = ticket(&mut c).await;
    let request = device.verify_ticket(&ticket).unwrap();
    assert_eq!((request.columns, request.rows), (100, 30));

    let mut browser = Browser::open(&bed, &bed.admin, address(&opened))
        .await
        .unwrap();
    // Typed before the device is there.
    browser.type_in(b"early").await;
    let mut shell = device.connect_terminal(ticket.clone()).await.unwrap();
    assert!(matches!(told(&mut shell).await, Body::TerminalData(d) if d.data == b"early"));
    assert_eq!(
        browser.control().await,
        json!({ "type": "typed", "bytes": 5 })
    );
    browser
        .say(json!({ "type": "size", "columns": 0, "rows": 43 }))
        .await;
    let Body::TerminalSize(size) = told(&mut shell).await else {
        panic!("no size");
    };
    assert_eq!((size.columns, size.rows), (2, 43));
    let data = b"hello\x1b[0m".to_vec();
    shell
        .send(TerminalData { data: data.clone() })
        .await
        .unwrap();
    assert_eq!(browser.shown(Duration::from_millis(200)).await, data);
    browser.drawn().await;
    // Neither address nor ticket is good twice.
    assert_eq!(
        Browser::open(&bed, &bed.admin, address(&opened))
            .await
            .err(),
        Some(404)
    );
    let mut second = device.connect_terminal(ticket).await.unwrap();
    assert!(second.next_within(SOON).await.is_err());

    // Far more than the browser draws: only so much is on its way.
    let piece = vec![b'x'; 16 << 10];
    let pour = tokio::spawn(async move {
        for _ in 0..256 {
            let data = piece.clone();
            shell.send(TerminalData { data }).await.unwrap();
        }
        shell
    });
    let first = browser.shown(Duration::from_millis(500)).await.len();
    assert!((256 << 10..300 << 10).contains(&first), "{first}");
    // What is typed gets through all the same, and the connection breaks.
    browser.type_in(&[3]).await;
    assert_eq!(browser.control().await["bytes"], 6);
    let position = browser.position;
    drop(browser);
    let uri = format!(
        "/terminal-sessions/{}/attach",
        opened["id"].as_str().unwrap()
    );
    let (status, again) = bed.post(&bed.admin, &uri, None).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    let at = format!("{}&position={position}", address(&again));
    let mut browser = Browser::open(&bed, &bed.admin, &at).await.unwrap();
    assert_eq!(browser.position, position);
    browser.drawn().await;
    let all = 256 * (16 << 10) + 9;
    while browser.position < all {
        let more = browser.shown(Duration::from_millis(50)).await;
        assert!(more.iter().all(|b| *b == b'x'));
        browser.drawn().await;
    }
    assert_eq!(browser.position, all);

    let mut shell = pour.await.unwrap();
    assert!(matches!(told(&mut shell).await, Body::TerminalData(d) if d.data == [3]));
    let reason = String::new();
    shell.send(TerminalEnd { reason }).await.unwrap();
    assert_eq!(browser.ended(SOON).await, "the shell ended");
    let sessions = bed.sessions(&device.id).await;
    let s = &sessions[0];
    assert_eq!(s["end_reason"], "the shell ended");
    assert_eq!(
        (&s["bytes_typed"], &s["bytes_shown"]),
        (&json!(6), &json!(all))
    );
    assert!(!s["started_at"].is_null() && s["shell"] == "login_shell");
    assert!(bed.actions().await.contains(&"terminal.open".to_owned()));
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn only_who_may_has_one_and_at_most_four(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let other = company(&bed.app, &bed.admin, "Globex").await;
    let away = bed.device(2).await;
    let (device, mut c) = bed.online(1).await;
    let rae = bed
        .limited("rae@example.com", Role::ReadOnly, &[&bed.company.id])
        .await;
    let tess = bed
        .limited("tess@example.com", Role::Technician, &[&other.id])
        .await;
    let sam = bed
        .limited("sam@example.com", Role::Technician, &[&bed.company.id])
        .await;
    assert_eq!(
        bed.terminal(&rae, &device.id).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        bed.terminal(&tess, &device.id).await.0,
        StatusCode::NOT_FOUND
    );
    let (status, problem) = bed.terminal(&sam, &away.id).await;
    assert_eq!(
        (status, &problem["code"]),
        (StatusCode::CONFLICT, &json!("offline"))
    );
    let shell = json!({ "columns": 80, "rows": 24, "shell": "powershell" });
    let uri = format!("/devices/{}/terminal", device.id);
    assert_eq!(
        bed.post(&sam, &uri, Some(shell)).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );

    let (status, mine) = bed.terminal(&sam, &device.id).await;
    assert_eq!(status, StatusCode::CREATED);
    // It is nobody else's, administrator or not.
    for s in [&bed.admin, &tess] {
        assert_eq!(
            Browser::open(&bed, s, address(&mine)).await.err(),
            Some(404)
        );
        let uri = format!("/terminal-sessions/{}/attach", mine["id"].as_str().unwrap());
        assert_eq!(bed.post(s, &uri, None).await.0, StatusCode::NOT_FOUND);
    }
    let mut browser = Browser::open(&bed, &sam, address(&mine)).await.unwrap();
    for _ in 1..4 {
        assert_eq!(bed.terminal(&sam, &device.id).await.0, StatusCode::CREATED);
    }
    let (status, problem) = bed.terminal(&sam, &device.id).await;
    assert_eq!(
        (status, &problem["code"]),
        (StatusCode::CONFLICT, &json!("too_many"))
    );

    // The device says no to one of them.
    let refused = ticket(&mut c).await;
    c.send(wire::CommandRefused {
        purpose: wire::command_refused::Purpose::Terminal.into(),
        id: refused.session_id,
        reason: "it has expired".into(),
    })
    .await
    .unwrap();
    assert_eq!(
        browser.ended(SOON).await,
        "the device refused it: it has expired"
    );

    // Somebody ends another one, and the rest end with the device.
    let (_, last) = bed.terminal(&sam, &device.id).await;
    let mut browser = Browser::open(&bed, &sam, address(&last)).await.unwrap();
    let uri = format!(
        "/api/v1/rmm/terminal-sessions/{}",
        last["id"].as_str().unwrap()
    );
    let send = |s| bed.app.send(Method::DELETE, &uri, None, s);
    assert_eq!(send(&rae).await.status, StatusCode::FORBIDDEN);
    assert_eq!(send(&tess).await.status, StatusCode::NOT_FOUND);
    assert_eq!(send(&bed.admin).await.status, StatusCode::NO_CONTENT);
    assert_eq!(browser.ended(SOON).await, "ended by Test User");
    let uri = format!("/devices/{}/archive", device.id);
    bed.ok(Method::POST, &uri, None).await;
    let left: i64 = sqlx::query_scalar(
        "select count(*) from rmm_terminal_sessions where end_reason <> 'the device was archived'",
    )
    .fetch_one(&bed.app.pool)
    .await
    .unwrap();
    assert!(left <= 2);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn it_ends_when_the_policy_or_the_user_changes(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let (device, _c) = bed.online(1).await;
    let sam = bed
        .limited("sam@example.com", Role::Technician, &[&bed.company.id])
        .await;
    let (_, his) = bed.terminal(&sam, &device.id).await;
    let mut his = Browser::open(&bed, &sam, address(&his)).await.unwrap();
    let (_, ours) = bed.terminal(&bed.admin, &device.id).await;
    let mut ours = Browser::open(&bed, &bed.admin, address(&ours))
        .await
        .unwrap();

    let out = bed
        .app
        .send(Method::POST, "/api/v1/auth/logout", None, &sam)
        .await;
    assert!(out.status.is_success());

    let list = bed.ok(Method::GET, "/policies", None).await;
    let policy = list["items"].as_array().unwrap()[0].clone();
    let uri = format!("/policies/{}", policy["id"].as_str().unwrap());
    let policy = bed.ok(Method::GET, &uri, None).await;
    let mut body = json!({});
    for field in [
        "name",
        "description",
        "monitoring",
        "remote_access",
        "kind",
        "scripts",
    ] {
        body[field] = policy[field].clone();
    }
    body["terminal"] = json!(false);
    bed.ok(Method::PUT, &uri, Some(body)).await;
    let limit = Duration::from_secs(15);
    assert_eq!(his.ended(limit).await, "the user was signed out");
    let reason = ours.ended(limit).await;
    assert!(
        reason.ends_with("has Terminal off") || reason == "the device did not answer",
        "{reason}"
    );
    let (status, problem) = bed.terminal(&bed.admin, &device.id).await;
    assert_eq!(
        (status, &problem["code"]),
        (StatusCode::CONFLICT, &json!("terminal_off"))
    );
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_refusal_waits_for_the_browser(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let (device, mut c) = bed.online(1).await;
    let (_, opened) = bed.terminal(&bed.admin, &device.id).await;
    let refused = ticket(&mut c).await;
    c.send(wire::CommandRefused {
        purpose: wire::command_refused::Purpose::Terminal.into(),
        id: refused.session_id,
        reason: "its policy has Terminal off".into(),
    })
    .await
    .unwrap();
    assert_eq!(bed.sessions(&device.id).await.len(), 1);
    let mut late = Browser::connect(&bed, &bed.admin, address(&opened))
        .await
        .unwrap();
    assert_eq!(
        late.ended(SOON).await,
        "the device refused it: its policy has Terminal off"
    );
}

/// The agent's own code and this machine's shell, behind the same server.
#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_real_shell_answers(pool: PgPool) {
    use tokio::sync::{mpsc, watch};

    let bed = Bed::new(pool).await;
    let (device, mut c) = bed.online(1).await;
    // It connects by another name than a simulated one signs.
    let host = bed.server.replacen("http://", "", 1);
    let family = if cfg!(windows) { "windows" } else { "linux" };
    sqlx::query("update rmm_devices set server_host = $1, os_family = $2")
        .bind(&host)
        .bind(family)
        .execute(&bed.app.pool)
        .await
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let identity = dir.path().join("device.toml");
    link::Identity {
        server_url: bed.server.clone(),
        device_id: device.id.clone(),
        key: signing::Key::from_base64(&device.key.to_base64()).unwrap(),
        command_key: Some(device.command_key),
    }
    .save(&identity)
    .unwrap();
    let outbox = link::Outbox::default();
    let policy = watch::Sender::new(Some(wire::Policy {
        terminal: true,
        ..wire::Policy::default()
    }));
    let (say, messages) = mpsc::unbounded_channel();
    tokio::spawn(terminals::terminals(agent::Commands {
        outbox: outbox.clone(),
        queues: link::Queues::open(dir.path()),
        state: dir.path().to_owned(),
        identity,
        version: "1.0.0".into(),
        policy: policy.subscribe(),
        revoked: watch::Sender::new(false).subscribe(),
        connected: tokio::sync::watch::Sender::new(true).subscribe(),
        messages,
        patched: watch::Sender::new(None),
        busy: watch::Sender::new(false),
    }));

    let (_, opened) = bed.terminal(&bed.admin, &device.id).await;
    let mut browser = Browser::open(&bed, &bed.admin, address(&opened))
        .await
        .unwrap();
    let ticket = ticket(&mut c).await;
    let open = |ticket: &TerminalTicket| {
        let ticket = Some(ticket.clone());
        say.send(Body::OpenTerminal(wire::OpenTerminal { ticket }))
            .unwrap();
    };
    open(&ticket);
    let ask = if cfg!(windows) {
        "echo \"made $(1+1) it\"\r"
    } else {
        "echo \"made $((1+1)) it\"\r"
    };
    browser.type_in(ask.as_bytes()).await;
    let mut text = String::new();
    while !text.contains("made 2 it") {
        let shown = browser.shown(Duration::from_millis(100)).await;
        text.push_str(&String::from_utf8_lossy(&shown));
        browser.drawn().await;
    }
    let refusals = || -> Vec<String> {
        let messages = outbox.messages().into_iter();
        messages
            .filter_map(|m| match m.body {
                Some(wire::agent_message::Body::CommandRefused(r)) => Some(r.reason),
                _ => None,
            })
            .collect()
    };
    // The same ticket again, one that was changed, and one with the switch
    // off: the agent itself says no.
    open(&ticket);
    let mut changed = ticket.clone();
    changed.request.push(0);
    open(&changed);
    while refusals().len() < 2 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    policy.send_replace(Some(wire::Policy::default()));
    let reason = browser.ended(SOON).await;
    assert_eq!(reason, "this device's policy has Terminal off");
    open(&ticket);
    while refusals().len() < 3 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        refusals(),
        [
            "it was used before",
            "the signature is not valid",
            "this device's policy has Terminal off"
        ]
    );
}
