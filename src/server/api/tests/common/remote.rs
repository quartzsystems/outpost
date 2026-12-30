// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The server, a device whose remote agent is the real one, and lines between
//! them that can be cut.

#![allow(dead_code)]

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::http::{Method, StatusCode};
use client::Options;
use input::{Recorder, clipboard};
use outpost_remote_agent::{Desk, Held, InProcess, Kit, Pretend, sessions_on};
use sim::{Device, Machine};
use sqlx::PgPool;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional},
    net::{TcpListener, TcpSocket, TcpStream},
    sync::{mpsc, watch},
    time::{Instant, sleep_until},
};
use wire::remote::StartStream;

use crate::common::{Session, TestApp, bed::Bed};

pub const LIMIT: Duration = Duration::from_secs(20);

/// A device whose remote agent is the real one.
pub struct Real {
    pub bed: Bed,
    pub device: String,
    pub input: Recorder,
    pub held: Held,
    pub clipboard: clipboard::Pretend,
    pub sound: sound::Pretend,
    pub stage: InProcess,
    pub policy: watch::Sender<Option<wire::Policy>>,
    pub busy: watch::Sender<bool>,
    /// The device was archived.
    pub revoked: watch::Sender<bool>,
    pub machine: Device,
    /// The agent and its standing connection.
    pub runs: Mutex<Vec<tokio::task::AbortHandle>>,
    pub dir: tempfile::TempDir,
}

/// Between a side and the server, to be cut.
pub struct Line {
    pub address: String,
    pub cut: watch::Sender<u32>,
    /// Everything that went through, both ways.
    pub heard: Arc<Mutex<Vec<u8>>>,
}

impl Line {
    pub async fn to(server: &str) -> Self {
        Self::carrying(server, None).await
    }

    /// One that carries no more than so many bits a second to the viewer.
    pub async fn narrow(server: &str, bits_per_second: u32) -> Self {
        Self::carrying(server, Some(bits_per_second)).await
    }

    pub async fn carrying(server: &str, bits_per_second: Option<u32>) -> Self {
        let to = server.replacen("http://", "", 1);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let cut = watch::Sender::new(0);
        let heard = Arc::new(Mutex::new(Vec::new()));
        let (cuts, hears) = (cut.clone(), heard.clone());
        tokio::spawn(async move {
            while let Ok((from, _)) = listener.accept().await {
                let mut cut = cuts.subscribe();
                cut.mark_unchanged();
                let (to, hears) = (to.clone(), hears.clone());
                tokio::spawn(async move {
                    // What waits here is late: as little as in a good router.
                    let socket = TcpSocket::new_v4().unwrap();
                    if bits_per_second.is_some() {
                        socket.set_recv_buffer_size(64 << 10).unwrap();
                    }
                    let to = socket.connect(to.parse().unwrap()).await.unwrap();
                    from.set_nodelay(true).unwrap();
                    to.set_nodelay(true).unwrap();
                    if let Some(rate) = bits_per_second {
                        tokio::select! {
                            () = squeeze(from, to, rate) => {}
                            _ = cut.changed() => {}
                        }
                        return;
                    }
                    let hear = |b: &[u8]| hears.lock().unwrap().extend_from_slice(b);
                    let mut from = tokio_util::io::InspectReader::new(from, hear);
                    let mut to = tokio_util::io::InspectReader::new(to, hear);
                    tokio::select! {
                        _ = copy_bidirectional(&mut from, &mut to) => {}
                        _ = cut.changed() => {}
                    }
                });
            }
        });
        Self {
            address,
            cut,
            heard,
        }
    }

    /// Whether this went through, in either direction. A viewer's WebSocket
    /// masks what it sends with four bytes again and again, which fall out
    /// when every byte is compared with the fourth after it.
    pub fn heard(&self, what: &[u8]) -> bool {
        let unmasked =
            |b: &[u8]| -> Vec<u8> { b.iter().zip(&b[4..]).map(|(a, b)| a ^ b).collect() };
        let what = unmasked(what);
        let heard = unmasked(&self.heard.lock().unwrap());
        heard.windows(what.len()).any(|w| w == what)
    }

    pub fn cut(&self) {
        self.cut.send_modify(|c| *c += 1);
    }
}

/// Passes on what comes from the server only as fast as this.
async fn squeeze(viewer: TcpStream, server: TcpStream, bits_per_second: u32) {
    let ((mut from_viewer, mut to_viewer), (mut from_server, mut to_server)) =
        (viewer.into_split(), server.into_split());
    let down = async {
        let mut piece = vec![0; 8 << 10];
        let mut free = Instant::now();
        while let Ok(n @ 1..) = from_server.read(&mut piece).await {
            let takes = n as f64 * 8.0 / f64::from(bits_per_second);
            free = free.max(Instant::now()) + Duration::from_secs_f64(takes);
            sleep_until(free).await;
            if to_viewer.write_all(&piece[..n]).await.is_err() {
                break;
            }
        }
    };
    let up = tokio::io::copy(&mut from_viewer, &mut to_server);
    tokio::select! {
        () = down => {}
        _ = up => {}
    }
}

impl Real {
    pub async fn new(pool: PgPool) -> Self {
        let (input, held) = (Recorder::default(), Held::default());
        let clipboard = clipboard::Pretend::default();
        let sound = sound::Pretend::default();
        let kit = Pretend {
            desk: Desk::of(&[(320, 180)]),
            input: input.clone(),
            held: held.clone(),
            clipboard: clipboard.clone(),
            sound: sound.clone(),
            ..Pretend::default()
        };
        let real = Self::with(pool, kit, input).await;
        Self {
            held,
            clipboard,
            sound,
            ..real
        }
    }

    /// With displays of these sizes beside each other.
    pub async fn with_displays(pool: PgPool, sizes: &[(u32, u32)]) -> (Self, Desk) {
        let (input, desk) = (Recorder::default(), Desk::of(sizes));
        let held = Held::default();
        let kit = Pretend {
            desk: desk.clone(),
            input: input.clone(),
            held: held.clone(),
            clipboard: clipboard::Pretend::default(),
            ..Pretend::default()
        };
        let real = Self::with(pool, kit, input).await;
        (Self { held, ..real }, desk)
    }

    pub async fn with(pool: PgPool, kit: impl Kit + 'static, input: Recorder) -> Self {
        let app = TestApp::with_state(pool, |mut s| {
            s.remote = s.remote.with_limits(remote::Limits {
                ticket: Duration::from_secs(10),
                away: Duration::from_secs(4),
                // Long enough on a computer that does much else.
                restart: Duration::from_secs(15),
            });
            s
        });
        let bed = Bed::with(app).await;
        let device = Device::enroll(&bed.server, &bed.token().await, &Machine::windows(1))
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
        let policy = watch::Sender::new(Some(wire::Policy {
            remote_access: true,
            ..wire::Policy::default()
        }));
        let real = Self {
            device: device.id.clone(),
            machine: device,
            bed,
            input,
            held: Held::default(),
            clipboard: clipboard::Pretend::default(),
            sound: sound::Pretend::default(),
            stage: InProcess::new(Arc::new(kit)),
            policy,
            busy: watch::Sender::new(false),
            revoked: watch::Sender::new(false),
            runs: Mutex::default(),
            dir,
        };
        real.comes_up().await;
        real
    }

    /// The device has started: its agent does, and connects.
    pub async fn comes_up(&self) {
        let (say, messages) = mpsc::unbounded_channel();
        let outbox = link::Outbox::default();
        let agent = tokio::spawn(sessions_on(
            agent::Sessions {
                outbox: outbox.clone(),
                state: self.dir.path().to_owned(),
                identity: self.dir.path().join("device.toml"),
                version: "1.0.0".into(),
                policy: self.policy.subscribe(),
                revoked: self.revoked.subscribe(),
                messages,
                busy: self.busy.clone(),
            },
            Arc::new(self.stage.clone()),
        ));
        // The standing connection is a simulated one that passes orders on.
        let mut standing = self.machine.connect(signing::Role::Remote).await.unwrap();
        // It connects by another name than a simulated one signs.
        sqlx::query("update rmm_devices set server_host = $1")
            .bind(self.bed.server.replacen("http://", "", 1))
            .execute(&self.bed.app.pool)
            .await
            .unwrap();
        // As a real one does, once it has its policy.
        standing.send(wire::PolicyApplied::default()).await.unwrap();
        let standing = tokio::spawn(async move {
            let mut said = Vec::new();
            let mut soon = tokio::time::interval(Duration::from_millis(5));
            let mut heartbeat = tokio::time::interval(wire::HEARTBEAT_EVERY);
            loop {
                tokio::select! {
                    body = standing.next() => match body {
                        Ok(body) => drop(say.send(body)),
                        Err(_) => break,
                    },
                    _ = heartbeat.tick() => {
                        if standing.send(wire::Heartbeat {}).await.is_err() {
                            break;
                        }
                    }
                    _ = soon.tick() => {
                        let all = outbox.messages();
                        for new in all.iter().filter(|m| !said.contains(*m)) {
                            let _ = standing.send(new.clone()).await;
                        }
                        said = all;
                    }
                }
            }
        });
        self.is_online(true).await;
        let mut runs = self.runs.lock().unwrap();
        runs.extend([agent.abort_handle(), standing.abort_handle()]);
    }

    /// The device looks for the server at this address from now on.
    pub async fn is_told_of(&self, server: &str) {
        let path = self.dir.path().join("device.toml");
        let mut identity = link::Identity::load(&path).unwrap();
        identity.server_url = server.into();
        identity.save(&path).unwrap();
        sqlx::query("update rmm_devices set server_host = $1")
            .bind(server.replacen("http://", "", 1))
            .execute(&self.bed.app.pool)
            .await
            .unwrap();
    }

    pub async fn goes_down(&self) {
        for run in self.runs.lock().unwrap().drain(..) {
            run.abort();
        }
        self.is_online(false).await;
    }

    pub async fn is_online(&self, online: bool) {
        let said = if online { "online" } else { "offline" };
        self.bed
            .until(&self.device, said, |v| {
                v["agents"]["remote"]["online"] == online
            })
            .await;
    }

    /// What was used in all sessions, in order.
    pub async fn events(&self) -> Vec<String> {
        sqlx::query_scalar("select what from remote_session_events order by id")
            .fetch_all(&self.bed.app.pool)
            .await
            .unwrap()
    }

    /// The latest session, as the web UI has it.
    pub async fn session(&self) -> serde_json::Value {
        let id: uuid::Uuid =
            sqlx::query_scalar("select id from remote_sessions order by created_at desc limit 1")
                .fetch_one(&self.bed.app.pool)
                .await
                .unwrap();
        let uri = format!("/api/v1/remote/sessions/{id}");
        let (status, session) = self.bed.app.get_as(&uri, &self.bed.admin).await;
        assert_eq!(status, StatusCode::OK, "{session}");
        session
    }

    /// Whether the server's record comes to say, soon, that the device is
    /// waited for, or is not.
    pub async fn is_waited_for(&self, waited: bool) -> bool {
        for _ in 0..400 {
            let is: bool =
                sqlx::query_scalar("select waiting_since is not null from remote_sessions")
                    .fetch_one(&self.bed.app.pool)
                    .await
                    .unwrap();
            if is == waited {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        false
    }

    /// Starts a session, for a viewer that connects to `server`.
    pub async fn start(&self, server: &str) -> Options {
        self.start_as(server, &self.bed.admin).await
    }

    pub async fn start_as(&self, server: &str, who: &Session) -> Options {
        let uri = format!("/api/v1/remote/devices/{}/sessions", self.device);
        let res = self.bed.app.send(Method::POST, &uri, None, who).await;
        assert_eq!(res.status, StatusCode::CREATED, "{}", res.json());
        let link = res.json()["link"].as_str().unwrap().to_owned();
        Options {
            server_url: server.to_owned(),
            ticket: client::link::Link::parse(&link).unwrap().ticket,
            version: "0.1.0".into(),
            start: StartStream::default(),
            state: self.dir.path().join("viewer"),
        }
    }

    /// The reason of the latest session, once it has ended.
    pub async fn reason(&self) -> String {
        for _ in 0..400 {
            let reason: Option<String> = sqlx::query_scalar(
                "select end_reason from remote_sessions order by created_at desc limit 1",
            )
            .fetch_one(&self.bed.app.pool)
            .await
            .unwrap();
            if let Some(reason) = reason {
                return reason;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("the session does not end");
    }
}
