// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Whole remote desktop sessions: the server, the real agent with a test
//! pattern for a screen, and a viewer without a window.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::http::{Method, StatusCode};
use client::{Command, Event, Options, State, headless};
use common::{Session, TestApp, bed::Bed};
use input::{
    Act, Button, Recorder,
    clipboard::{self, Clipboard, Hear},
};
use outpost_remote_agent::{
    Desk, Held, InProcess, Kit, Lost, Pretend, PretendSession, sessions_on,
};
use sim::{Device, Machine};
use sqlx::PgPool;
use tokio::{
    io::copy_bidirectional,
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpSocket, TcpStream},
    sync::{mpsc, watch},
    time::{Instant, sleep_until},
};
use video::{Decoder, tiles::TileDecoder};
use wire::{
    Message as _,
    remote::{
        Codec, Happened, InputTag, KeyChanged, LogonSession, PointerButton, PointerMoved, Quality,
        SecureAttention, SetSwitch, StartStream, Switch, TypeText, What, pointer_button,
    },
};

const LIMIT: Duration = Duration::from_secs(20);

/// A device whose remote agent is the real one.
struct Real {
    bed: Bed,
    device: String,
    input: Recorder,
    held: Held,
    clipboard: clipboard::Pretend,
    stage: InProcess,
    policy: watch::Sender<Option<wire::Policy>>,
    busy: watch::Sender<bool>,
    machine: Device,
    /// The agent and its standing connection.
    runs: Mutex<Vec<tokio::task::AbortHandle>>,
    dir: tempfile::TempDir,
}

/// Between a side and the server, to be cut.
struct Line {
    address: String,
    cut: watch::Sender<u32>,
    /// Everything that went through, both ways.
    heard: Arc<Mutex<Vec<u8>>>,
}

impl Line {
    async fn to(server: &str) -> Self {
        Self::carrying(server, None).await
    }

    /// One that carries no more than so many bits a second to the viewer.
    async fn narrow(server: &str, bits_per_second: u32) -> Self {
        Self::carrying(server, Some(bits_per_second)).await
    }

    async fn carrying(server: &str, bits_per_second: Option<u32>) -> Self {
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
    fn heard(&self, what: &[u8]) -> bool {
        let unmasked =
            |b: &[u8]| -> Vec<u8> { b.iter().zip(&b[4..]).map(|(a, b)| a ^ b).collect() };
        let what = unmasked(what);
        let heard = unmasked(&self.heard.lock().unwrap());
        heard.windows(what.len()).any(|w| w == what)
    }

    fn cut(&self) {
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
    async fn new(pool: PgPool) -> Self {
        let (input, held) = (Recorder::default(), Held::default());
        let clipboard = clipboard::Pretend::default();
        let kit = Pretend {
            desk: Desk::of(&[(320, 180)]),
            input: input.clone(),
            held: held.clone(),
            clipboard: clipboard.clone(),
            has_no_encoder: false,
        };
        let real = Self::with(pool, kit, input).await;
        Self {
            held,
            clipboard,
            ..real
        }
    }

    /// With displays of these sizes beside each other.
    async fn with_displays(pool: PgPool, sizes: &[(u32, u32)]) -> (Self, Desk) {
        let (input, desk) = (Recorder::default(), Desk::of(sizes));
        let kit = Pretend {
            desk: desk.clone(),
            input: input.clone(),
            held: Held::default(),
            clipboard: clipboard::Pretend::default(),
            has_no_encoder: false,
        };
        (Self::with(pool, kit, input).await, desk)
    }

    async fn with(pool: PgPool, kit: impl Kit + 'static, input: Recorder) -> Self {
        let app = TestApp::with_state(pool, |mut s| {
            s.remote = s.remote.with_limits(remote::Limits {
                ticket: Duration::from_secs(10),
                away: Duration::from_secs(4),
                restart: Duration::from_secs(5),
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
            stage: InProcess::new(Arc::new(kit)),
            policy,
            busy: watch::Sender::new(false),
            runs: Mutex::default(),
            dir,
        };
        real.comes_up().await;
        real
    }

    /// The device has started: its agent does, and connects.
    async fn comes_up(&self) {
        let (say, messages) = mpsc::unbounded_channel();
        let agent = tokio::spawn(sessions_on(
            agent::Sessions {
                outbox: link::Outbox::default(),
                state: self.dir.path().to_owned(),
                identity: self.dir.path().join("device.toml"),
                version: "1.0.0".into(),
                policy: self.policy.subscribe(),
                revoked: watch::Sender::new(false).subscribe(),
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
        let standing = tokio::spawn(async move {
            while let Ok(body) = standing.next().await {
                let _ = say.send(body);
            }
        });
        self.is_online(true).await;
        let mut runs = self.runs.lock().unwrap();
        runs.extend([agent.abort_handle(), standing.abort_handle()]);
    }

    /// The device looks for the server at this address from now on.
    async fn is_told_of(&self, server: &str) {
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

    async fn goes_down(&self) {
        for run in self.runs.lock().unwrap().drain(..) {
            run.abort();
        }
        self.is_online(false).await;
    }

    async fn is_online(&self, online: bool) {
        let said = if online { "online" } else { "offline" };
        self.bed
            .until(&self.device, said, |v| {
                v["agents"]["remote"]["online"] == online
            })
            .await;
    }

    /// What was used in all sessions, in order.
    async fn events(&self) -> Vec<String> {
        sqlx::query_scalar("select what from remote_session_events order by id")
            .fetch_all(&self.bed.app.pool)
            .await
            .unwrap()
    }

    async fn is_waited_for(&self) -> bool {
        sqlx::query_scalar("select waiting_since is not null from remote_sessions")
            .fetch_one(&self.bed.app.pool)
            .await
            .unwrap()
    }

    /// Starts a session, for a viewer that connects to `server`.
    async fn start(&self, server: &str) -> Options {
        self.start_as(server, &self.bed.admin).await
    }

    async fn start_as(&self, server: &str, who: &Session) -> Options {
        let uri = format!("/api/v1/remote/devices/{}/sessions", self.device);
        let res = self.bed.app.send(Method::POST, &uri, None, who).await;
        assert_eq!(res.status, StatusCode::CREATED, "{}", res.json());
        let link = res.json()["link"].as_str().unwrap().to_owned();
        Options {
            server_url: server.to_owned(),
            ticket: client::link::Link::parse(&link).unwrap().ticket,
            version: "0.1.0".into(),
            start: StartStream::default(),
        }
    }

    /// The reason of the latest session, once it has ended.
    async fn reason(&self) -> String {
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

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn pictures_arrive_as_they_were_captured(pool: PgPool) {
    let real = Real::new(pool).await;
    let options = real.start(&real.bed.server).await;
    let report = headless::view(options, 60, LIMIT).await;
    println!("{report}");
    assert_eq!(report.pictures, 60);
    assert_eq!((report.wrong, report.lost), (0, 0));
    assert_eq!(report.skipped, report.dropped);
    assert!(report.notices.is_empty(), "{:?}", report.notices);
    assert_eq!(report.stream.as_ref().unwrap().width, 320);
    assert_eq!(real.reason().await, "it has seen enough");
    // Every stage of every picture is known once the clocks are compared.
    assert!(report.summary.stages().iter().all(Option::is_some));
    // The agent is done as well.
    let mut busy = real.busy.subscribe();
    let idle = busy.wait_for(|b| !b);
    tokio::time::timeout(LIMIT, idle).await.unwrap().unwrap();
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn input_is_done_in_order_and_nothing_stays_held(pool: PgPool) {
    let real = Real::new(pool).await;
    let options = real.start(&real.bed.server).await;
    let (say, commands) = mpsc::unbounded_channel();
    let tell = say.clone();
    let done = Mutex::new(Vec::new());
    let report = headless::view_with(options, 1000, LIMIT, say, commands, |event| match event {
        // Before this nobody can know where to point.
        Event::Displays(_) => {
            for n in 1..=200u64 {
                let tag = Some(InputTag {
                    number: n,
                    at_us: 0,
                });
                let x = u32::try_from(n).unwrap();
                let message = PointerMoved {
                    display: 1,
                    x,
                    y: 7,
                    tag,
                };
                tell.send(Command::Say(message.into())).unwrap();
            }
            let key = KeyChanged {
                display: 1,
                scan_code: 0x5b,
                extended: true,
                down: true,
                tag: None,
            };
            tell.send(Command::Say(key.into())).unwrap();
            let button = PointerButton {
                display: 1,
                button: pointer_button::Button::Left.into(),
                down: true,
                x: 5,
                y: 6,
                tag: Some(InputTag {
                    number: 201,
                    at_us: 0,
                }),
            };
            tell.send(Command::Say(button.into())).unwrap();
        }
        Event::InputDone(number, _) => {
            done.lock().unwrap().push(*number);
            if *number == 201 {
                tell.send(Command::End("done".into())).unwrap();
            }
        }
        _ => {}
    })
    .await;
    assert_eq!(report.ended, "done");
    assert_eq!(*done.lock().unwrap(), (1..=201).collect::<Vec<_>>());
    assert_eq!(real.reason().await, "done");
    let (extended, code, button) = (true, 0x5b, Button::Left);
    let mut expected: Vec<Act> = (1..=200).map(|x| Act::Move { x, y: 7 }).collect();
    expected.extend([
        Act::Key {
            code,
            extended,
            down: true,
        },
        Act::Move { x: 5, y: 6 },
        Act::Button { button, down: true },
        // Nobody let go of these.
        Act::Button {
            button,
            down: false,
        },
        Act::Key {
            code,
            extended,
            down: false,
        },
    ]);
    for _ in 0..100 {
        if real.input.acts().len() >= expected.len() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(*real.input.acts(), expected);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_lost_viewer_comes_back_to_the_picture(pool: PgPool) {
    let real = Real::new(pool).await;
    let line = Line::to(&real.bed.server).await;
    let options = real.start(&line.address).await;
    let ticket = options.ticket.clone();
    let typed = InputTag {
        number: 0x1122_3344_5566_7788,
        at_us: 0x1234_5678_9abc_def0,
    };
    let (say, commands) = mpsc::unbounded_channel();
    let tell = say.clone();
    let done = Mutex::new(0);
    let (seen, joined) = (Mutex::new(0u32), Mutex::new(0u32));
    let report = headless::view_with(options, 120, LIMIT, say, commands, |event| match event {
        Event::State(State::Joined) => {
            *joined.lock().unwrap() += 1;
            let key = KeyChanged {
                display: 1,
                scan_code: 0x1e,
                extended: false,
                down: true,
                tag: Some(typed),
            };
            tell.send(Command::Say(key.into())).unwrap();
        }
        Event::InputDone(number, _) if *number == typed.number => *done.lock().unwrap() += 1,
        Event::Picture(_) => {
            let mut seen = seen.lock().unwrap();
            *seen += 1;
            if *seen == 40 || *seen == 80 {
                line.cut();
            }
        }
        _ => {}
    })
    .await;
    println!("{report}");
    assert_eq!(*joined.lock().unwrap(), 3);
    assert_eq!((report.pictures, report.wrong), (120, 0));
    assert_eq!(real.reason().await, "it has seen enough");
    // Whoever listens on the way, TLS or not, finds nothing to look at: not
    // what is shown, not even that it is a picture, nor what is typed. The
    // ticket is for the server, which reads it.
    assert!(*done.lock().unwrap() > 0);
    assert!(line.heard(ticket.as_bytes()), "this does not listen");
    assert!(
        !line.heard(&typed.encode_to_vec()),
        "keys can be read on the way"
    );
    let heard = line.heard.lock().unwrap();
    assert!(heard.len() > 100 * 320 * 180 * 4);
    let white = heard.windows(64).any(|w| w == [0xff; 64]);
    assert!(!white, "pixels can be read on the way");
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_narrow_line_costs_pictures_and_not_time(pool: PgPool) {
    let real = Real::new(pool).await;
    // For eleven of these a second, of the sixty there are.
    let line = Line::narrow(&real.bed.server, 20_000_000).await;
    let options = real.start(&line.address).await;
    let report = headless::view(options, 60, 3 * LIMIT).await;
    println!("{report}");
    assert_eq!((report.pictures, report.wrong, report.lost), (60, 0, 0));
    assert!(report.dropped > 60, "{} given up", report.dropped);
    assert_eq!(report.skipped, report.dropped);
    // Each takes 92 ms on this line, and waits for one or two others at most.
    let late = |s: &&client::stats::Shown| s.took()[6].is_some_and(|t| t > 700_000);
    let late = report.shown.iter().filter(late).count();
    assert!(late <= 3, "{late} pictures wait on the line");
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn the_policy_ends_it_at_the_device_too(pool: PgPool) {
    let real = Real::new(pool).await;
    let options = real.start(&real.bed.server).await;
    let (say, commands) = mpsc::unbounded_channel();
    let report = headless::view_with(options, 1000, LIMIT, say, commands, |event| {
        if matches!(event, Event::Picture(p) if p.frame.number == 5) {
            real.policy.send_replace(Some(wire::Policy::default()));
        }
    })
    .await;
    let reason = "this device's policy has Remote Access off";
    assert_eq!(report.ended, reason);
    assert_eq!(real.reason().await, reason);
}

fn showing(displays: &[u32]) -> StartStream {
    StartStream {
        all: displays.is_empty(),
        displays: displays.to_vec(),
        ..StartStream::default()
    }
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn all_displays_are_shown_at_once(pool: PgPool) {
    let sizes = [(320, 180), (400, 240), (240, 320)];
    let (real, _) = Real::with_displays(pool, &sizes).await;
    for shown in [&[][..], &[1, 3]] {
        let mut options = real.start(&real.bed.server).await;
        options.start = showing(shown);
        let report = headless::view(options, 90, LIMIT).await;
        println!("{report}");
        // Every frame is there, whichever display it is of, and every
        // picture is the one of its own display.
        assert_eq!((report.pictures, report.wrong, report.lost), (90, 0, 0));
        assert_eq!(report.skipped, report.dropped);
        let expected: Vec<u32> = if shown.is_empty() {
            vec![1, 2, 3]
        } else {
            shown.to_vec()
        };
        assert!(
            report.displays.keys().eq(&expected),
            "{:?}",
            report.displays
        );
        for (id, seen) in &report.displays {
            assert_eq!((seen.width, seen.height), sizes[*id as usize - 1]);
            assert_eq!(seen.streams, 1);
            assert!(seen.pictures > 10, "display {id}: {seen:?}");
        }
        assert_eq!(real.reason().await, "it has seen enough");
    }
}

/// What a viewer hears of the displays, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Heard {
    Displays(Vec<u32>),
    Stream(u32, u32, u32),
    /// A small picture of this display.
    Preview(u32),
    /// The logon sessions, and which one is shown.
    Sessions(Vec<u32>, u32),
    /// The switches that are on, but for the clipboard's, which is from the
    /// start.
    On(Vec<Switch>),
    Shared(bool),
    Copied(String),
    Notice(String),
    Restarting,
    MayRestart(bool),
    /// This one is off, for this reason.
    Off(Switch, String),
    /// This one cannot be used, for this reason.
    Cannot(Switch, String),
}

/// Waits until so many pictures of this display have come since it was asked.
struct Pictures(Mutex<std::collections::HashMap<u32, u32>>);

impl Pictures {
    fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::default()))
    }

    fn count(&self, display: u32) -> u32 {
        self.0.lock().unwrap().get(&display).copied().unwrap_or(0)
    }

    async fn more(&self, display: u32) {
        let enough = self.count(display) + 10;
        let until = Instant::now() + LIMIT;
        while self.count(display) < enough {
            assert!(Instant::now() < until, "display {display} is not shown");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

/// Waits until the viewer has heard this, and forgets what it heard before.
async fn hears(heard: &Mutex<Vec<Heard>>, what: Heard, within: Duration) {
    let began = Instant::now();
    while !heard.lock().unwrap().contains(&what) {
        assert!(began.elapsed() < within, "{what:?}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    heard.lock().unwrap().clear();
}

type Watched = (
    mpsc::UnboundedSender<Command>,
    Arc<Pictures>,
    Arc<Mutex<Vec<Heard>>>,
    tokio::task::JoinHandle<headless::Report>,
);

/// A viewer that goes on until it is told to end.
fn watch(options: Options) -> Watched {
    let (say, commands) = mpsc::unbounded_channel();
    let (pictures, heard) = (Pictures::new(), Arc::new(Mutex::new(Vec::new())));
    let (counted, hears, theirs) = (pictures.clone(), heard.clone(), say.clone());
    let viewer = tokio::spawn(async move {
        headless::view_with(
            options,
            u64::MAX,
            // For all steps of a test together: each has its own limit.
            6 * LIMIT,
            theirs,
            commands,
            |event| match event {
                Event::Picture(p) => {
                    let mut counted = counted.0.lock().unwrap();
                    *counted.entry(p.frame.display).or_default() += 1;
                }
                Event::Displays(d) => {
                    let ids = d.iter().map(|d| d.id).collect();
                    hears.lock().unwrap().push(Heard::Displays(ids));
                }
                Event::Stream(s) => {
                    let stream = Heard::Stream(s.display, s.width, s.height);
                    hears.lock().unwrap().push(stream);
                }
                Event::Preview(p) => {
                    let mut decoder = TileDecoder::new(p.width, p.height).unwrap();
                    assert!(decoder.decode(&p.data).unwrap().is_some());
                    hears.lock().unwrap().push(Heard::Preview(p.display));
                }
                Event::LogonSessions(s) => {
                    let ids = s.sessions.iter().map(|s| s.id).collect();
                    hears.lock().unwrap().push(Heard::Sessions(ids, s.shown));
                }
                Event::Switches(states) => {
                    let mut hears = hears.lock().unwrap();
                    for s in states {
                        if !s.ended.is_empty() {
                            hears.push(Heard::Off(s.switch(), s.ended.clone()));
                        }
                        if !s.unavailable.is_empty() {
                            hears.push(Heard::Cannot(s.switch(), s.unavailable.clone()));
                        }
                    }
                    let on = states.iter().filter(|s| s.on).map(|s| s.switch());
                    let (shared, on) = on.partition(|s| *s == Switch::ShareClipboard);
                    hears.push(Heard::On(on));
                    let shared: Vec<_> = shared;
                    hears.push(Heard::Shared(!shared.is_empty()));
                }
                Event::Notice(text) => {
                    hears.lock().unwrap().push(Heard::Notice(text.clone()));
                }
                Event::State(State::Restarting) => {
                    hears.lock().unwrap().push(Heard::Restarting);
                }
                Event::MayRestart(may) => {
                    hears.lock().unwrap().push(Heard::MayRestart(*may));
                }
                Event::Copied(text) => {
                    hears.lock().unwrap().push(Heard::Copied(text.clone()));
                }
                _ => {}
            },
        )
        .await
    });
    (say, pictures, heard, viewer)
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn what_is_not_looked_at_is_not_sent_and_the_rest_goes_on(pool: PgPool) {
    let (real, _) = Real::with_displays(pool, &[(320, 180), (400, 240)]).await;
    let mut options = real.start(&real.bed.server).await;
    options.start = showing(&[]);
    let (say, pictures, _, viewer) = watch(options);
    pictures.more(1).await;
    pictures.more(2).await;
    // Only the second one is looked at, as when it alone is chosen.
    say.send(Command::Show(showing(&[2]))).unwrap();
    pictures.more(2).await;
    let before = pictures.count(1);
    pictures.more(2).await;
    assert_eq!(pictures.count(1), before, "nobody looks at it");
    // Both again, as after its window was put back.
    say.send(Command::Show(showing(&[2, 1]))).unwrap();
    pictures.more(1).await;
    pictures.more(2).await;
    say.send(Command::End("done".into())).unwrap();
    let report = viewer.await.unwrap();
    assert_eq!(report.wrong, 0);
    // The one that went on being shown never began anew.
    let streams: Vec<u32> = report.displays.values().map(|s| s.streams).collect();
    assert_eq!(streams, [2, 1]);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn the_viewer_follows_a_desktop_that_changes(pool: PgPool) {
    let sizes = [(320, 180), (400, 240), (240, 200)];
    let (real, desk) = Real::with_displays(pool, &sizes).await;
    let mut options = real.start(&real.bed.server).await;
    options.start = showing(&[]);
    let (say, pictures, heard, viewer) = watch(options);
    for display in [1, 2, 3] {
        pictures.more(display).await;
    }
    let hears = async |what| hears(&heard, what, Duration::from_secs(1)).await;
    heard.lock().unwrap().clear();
    // One is unplugged.
    let unplugged = desk.displays().remove(1);
    hears(Heard::Displays(vec![1, 3])).await;
    pictures.more(3).await;
    let before = pictures.count(2);
    pictures.more(1).await;
    assert_eq!(pictures.count(2), before);
    // One turns, and one comes back.
    {
        let mut displays = desk.displays();
        (displays[1].width, displays[1].height) = (200, 240);
    }
    hears(Heard::Stream(3, 200, 240)).await;
    pictures.more(3).await;
    desk.displays().push(unplugged);
    hears(Heard::Stream(2, 400, 240)).await;
    pictures.more(2).await;
    say.send(Command::End("done".into())).unwrap();
    let report = viewer.await.unwrap();
    assert_eq!(report.wrong, 0);
    assert!(report.notices.is_empty(), "{:?}", report.notices);
    let streams: Vec<u32> = report.displays.values().map(|s| s.streams).collect();
    assert_eq!(streams, [1, 2, 2]);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn low_quality_is_half_as_large_and_no_more_than_allowed(pool: PgPool) {
    let (real, _) = Real::with_displays(pool, &[(1600, 200)]).await;
    let mut options = real.start(&real.bed.server).await;
    options.start.quality = Quality::Low.into();
    let (say, pictures, heard, viewer) = watch(options.clone());
    hears(&heard, Heard::Stream(1, 800, 100), LIMIT).await;
    pictures.more(1).await;
    let (began, before) = (Instant::now(), pictures.count(1));
    pictures.more(1).await;
    let seconds = began.elapsed().as_secs_f64();
    let rate = f64::from(pictures.count(1) - before) / seconds;
    assert!(rate < 18.0, "{rate} a second");
    let quality = |quality: Quality| StartStream {
        quality: quality.into(),
        ..options.start.clone()
    };
    say.send(Command::Show(quality(Quality::High))).unwrap();
    hears(&heard, Heard::Stream(1, 1600, 200), LIMIT).await;
    pictures.more(1).await;
    // These differ in what they allow, not in how the picture is made.
    say.send(Command::Show(quality(Quality::Medium))).unwrap();
    pictures.more(1).await;
    say.send(Command::End("done".into())).unwrap();
    let report = viewer.await.unwrap();
    assert_eq!((report.wrong, report.displays[&1].streams), (0, 2));
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn small_pictures_of_the_others_come_while_somebody_chooses(pool: PgPool) {
    let (real, _) = Real::with_displays(pool, &[(320, 180), (400, 240)]).await;
    let mut options = real.start(&real.bed.server).await;
    options.start = showing(&[1]);
    let (say, pictures, heard, viewer) = watch(options);
    pictures.more(1).await;
    let choosing = StartStream {
        previews: true,
        ..showing(&[1])
    };
    say.send(Command::Show(choosing)).unwrap();
    // The first at once, and then each second.
    for _ in 0..2 {
        hears(&heard, Heard::Preview(2), LIMIT).await;
    }
    say.send(Command::Show(showing(&[1]))).unwrap();
    pictures.more(1).await;
    heard.lock().unwrap().clear();
    tokio::time::sleep(Duration::from_millis(1300)).await;
    assert!(heard.lock().unwrap().is_empty(), "nobody asked for more");
    say.send(Command::End("done".into())).unwrap();
    let report = viewer.await.unwrap();
    assert_eq!((report.wrong, report.displays.len()), (0, 1));
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn another_logon_session_is_shown_and_left_as_it_was(pool: PgPool) {
    let real = Real::new(pool).await;
    let add = |id, width, active, unavailable: &str| {
        real.stage.all().push(PretendSession {
            about: LogonSession {
                id,
                user: format!("user {id}"),
                console: false,
                active,
                unavailable: unavailable.into(),
            },
            kit: Arc::new(Pretend {
                desk: Desk::of(&[(width, 200)]),
                input: Recorder::default(),
                held: Held::default(),
                clipboard: clipboard::Pretend::default(),
                has_no_encoder: false,
            }),
        });
    };
    let options = real.start(&real.bed.server).await;
    let choose = |session| {
        Command::Show(StartStream {
            windows_session: session,
            ..StartStream::default()
        })
    };
    let is_active = |id| {
        let all = real.stage.all();
        all.iter().any(|s| s.about.id == id && s.about.active)
    };
    let (say, pictures, heard, viewer) = watch(options);
    hears(&heard, Heard::Sessions(vec![1], 1), LIMIT).await;
    pictures.more(1).await;
    // Others sign in: one from afar, and one who left without signing out.
    add(2, 400, true, "");
    add(3, 480, false, "");
    add(4, 560, false, "Somebody would lose the screen.");
    let soon = Duration::from_secs(2);
    hears(&heard, Heard::Sessions(vec![1, 2, 3, 4], 1), soon).await;
    say.send(choose(2)).unwrap();
    hears(&heard, Heard::Stream(1, 400, 200), soon).await;
    pictures.more(1).await;
    say.send(choose(3)).unwrap();
    hears(&heard, Heard::Stream(1, 480, 200), soon).await;
    pictures.more(1).await;
    assert!(is_active(3));
    // What was made visible is left again; the other was visible before.
    say.send(choose(2)).unwrap();
    hears(&heard, Heard::Stream(1, 400, 200), soon).await;
    assert!(!is_active(3) && is_active(2));
    // It ends: the console is shown again.
    real.stage.all().retain(|s| s.about.id != 2);
    hears(&heard, Heard::Stream(1, 320, 180), soon).await;
    // One that cannot be shown changes nothing.
    say.send(choose(4)).unwrap();
    pictures.more(1).await;
    assert!(!is_active(4));
    say.send(choose(3)).unwrap();
    hears(&heard, Heard::Stream(1, 480, 200), soon).await;
    assert!(is_active(3));
    say.send(Command::End("done".into())).unwrap();
    let report = viewer.await.unwrap();
    assert_eq!(report.wrong, 0);
    assert_eq!(
        report.notices,
        [
            "That logon session has ended.",
            "Somebody would lose the screen."
        ]
    );
    let began = Instant::now();
    while is_active(3) {
        assert!(began.elapsed() < soon, "it is left with the session");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

const SWITCHES: [Switch; 3] = [Switch::BlockInput, Switch::BlankScreens, Switch::StayAwake];

fn set(switch: Switch, on: bool) -> Command {
    let switch = switch.into();
    Command::Say(SetSwitch { switch, on }.into())
}

/// Which of the device's switches are on, by what they do.
fn is_on(input: &Recorder, held: &Held) -> [bool; 3] {
    let held = held.get();
    [input.is_blocked(), held.cover.is_some(), held.awake]
}

async fn undone(input: &Recorder, held: &Held, within: Duration) {
    let began = Instant::now();
    while is_on(input, held) != [false; 3] {
        assert!(began.elapsed() < within, "{:?}", is_on(input, held));
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// Joins, and switches on whatever there is.
async fn all_on(real: &Real, options: Options) -> Watched {
    let watched = watch(options);
    let (say, _, heard, _) = &watched;
    hears(heard, Heard::On(vec![]), LIMIT).await;
    for (i, switch) in SWITCHES.into_iter().enumerate() {
        say.send(set(switch, true)).unwrap();
        hears(heard, Heard::On(SWITCHES[..=i].to_vec()), LIMIT).await;
    }
    assert_eq!(is_on(&real.input, &real.held), [true; 3]);
    watched
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn switches_are_confirmed_undone_and_written_down(pool: PgPool) {
    let real = Real::new(pool).await;
    let options = real.start(&real.bed.server).await;
    let (say, _, heard, viewer) = all_on(&real, options).await;
    // Off again, each by itself.
    say.send(set(Switch::StayAwake, false)).unwrap();
    hears(&heard, Heard::On(SWITCHES[..2].to_vec()), LIMIT).await;
    assert_eq!(is_on(&real.input, &real.held), [true, true, false]);
    // Somebody at the device presses Ctrl+Alt+Del; the cover cannot be kept.
    real.input.unblock();
    let why = "Somebody at the device pressed Ctrl+Alt+Del";
    hears(&heard, Heard::Off(Switch::BlockInput, why.into()), LIMIT).await;
    let lost = real.held.get().cover.take().unwrap();
    lost("a test took it".into());
    let off = Heard::Off(Switch::BlankScreens, "a test took it".into());
    hears(&heard, off, LIMIT).await;
    assert_eq!(is_on(&real.input, &real.held), [false; 3]);
    // The viewer says what it did itself, and nothing in the device's name.
    for (what, on) in [
        (What::SuspendInput, Some(true)),
        (What::StayAwake, Some(true)),
        (What::SuspendInput, Some(false)),
    ] {
        let what = what.into();
        say.send(Command::Note(Happened { what, on })).unwrap();
    }
    say.send(Command::Say(SecureAttention {}.into())).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    say.send(Command::End("done".into())).unwrap();
    assert_eq!(viewer.await.unwrap().wrong, 0);
    assert_eq!(real.reason().await, "done");
    let used: Vec<(String, Option<bool>)> =
        sqlx::query_as("select what, is_on from remote_session_events order by id")
            .fetch_all(&real.bed.app.pool)
            .await
            .unwrap();
    let mut used: Vec<_> = used.iter().map(|(w, on)| (w.as_str(), *on)).collect();
    // The two sides are heard in no certain order.
    let mine: Vec<_> = used
        .extract_if(.., |(w, _)| *w == "suspend_input")
        .collect();
    assert_eq!(
        mine,
        [
            ("suspend_input", Some(true)),
            ("suspend_input", Some(false))
        ]
    );
    assert_eq!(
        used,
        [
            ("share_clipboard", Some(true)),
            ("block_input", Some(true)),
            ("blank_screens", Some(true)),
            ("stay_awake", Some(true)),
            ("stay_awake", Some(false)),
            ("block_input", Some(false)),
            ("blank_screens", Some(false)),
            ("secure_attention", None),
        ]
    );
}

/// Waits until the device's clipboard has this.
async fn has(clipboard: &clipboard::Pretend, text: &str) {
    let began = Instant::now();
    while clipboard.text() != text {
        assert!(
            began.elapsed() < LIMIT,
            "{} bytes are not there",
            text.len()
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn what_is_copied_is_on_both_sides(pool: PgPool) {
    let real = Real::new(pool).await;
    let line = Line::to(&real.bed.server).await;
    let theirs = real.clipboard.clone();
    // What was copied before stays where it is.
    theirs.copy("a secret from before");
    let options = real.start(&line.address).await;
    let (say, pictures, heard, viewer) = watch(options);
    pictures.more(1).await;
    assert!(theirs.is_heard());
    {
        let heard = heard.lock().unwrap();
        assert!(heard.contains(&Heard::Shared(true)), "it is on by itself");
        assert!(!heard.iter().any(|h| matches!(h, Heard::Copied(_))));
    }
    // Both ways, as much as there may be.
    let large = "€uro ".repeat(clipboard::MOST / 7);
    for text in ["hello from the device", &large] {
        theirs.copy(text);
        hears(&heard, Heard::Copied(text.to_owned()), LIMIT).await;
    }
    for text in ["hello from the viewer", &large, "a\r\nb"] {
        say.send(Command::Copy(text.to_owned())).unwrap();
        has(&theirs, text).await;
    }
    // More is told, not sent.
    theirs.copy(&"a".repeat(clipboard::MOST + 1));
    // Off, nothing goes either way.
    say.send(set(Switch::ShareClipboard, false)).unwrap();
    hears(&heard, Heard::Shared(false), LIMIT).await;
    theirs.copy("not for the viewer");
    say.send(Command::Copy("not for the device".into()))
        .unwrap();
    pictures.more(1).await;
    assert_eq!(theirs.text(), "not for the viewer");
    assert!(!theirs.is_heard());
    // It stays off when the viewer comes back.
    line.cut();
    hears(&heard, Heard::Shared(false), LIMIT).await;
    say.send(set(Switch::ShareClipboard, true)).unwrap();
    hears(&heard, Heard::Shared(true), LIMIT).await;
    theirs.copy("shared again");
    hears(&heard, Heard::Copied("shared again".into()), LIMIT).await;
    // Nobody on the way could read any of it.
    assert!(!line.heard(b"hello from"));
    say.send(Command::End("done".into())).unwrap();
    let report = viewer.await.unwrap();
    assert_eq!(report.notices.len(), 1, "{:?}", report.notices);
    assert!(report.notices[0].contains("larger than 1 MB"));
    let began = Instant::now();
    while theirs.is_heard() {
        assert!(began.elapsed() < LIMIT, "it is heard after the session");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_text_is_typed_in_order_and_before_later_keys(pool: PgPool) {
    let real = Real::new(pool).await;
    let options = real.start(&real.bed.server).await;
    let (say, pictures, _, viewer) = watch(options);
    pictures.more(1).await;
    let text: String = ('!'..='~')
        .chain("é€😀".chars())
        .cycle()
        .take(1200)
        .collect();
    let typed = TypeText {
        text: format!("{text}\r\nend"),
    };
    let key = |down| KeyChanged {
        display: 1,
        scan_code: 0x1c,
        extended: false,
        down,
        tag: None,
    };
    say.send(Command::Say(typed.into())).unwrap();
    say.send(Command::Say(key(true).into())).unwrap();
    say.send(Command::Say(key(false).into())).unwrap();
    let enter = |down| Act::Key {
        code: 0x1c,
        extended: false,
        down,
    };
    let mut expected: Vec<Act> = format!("{text}\nend").chars().map(Act::Type).collect();
    expected.extend([enter(true), enter(false)]);
    let began = Instant::now();
    while real.input.acts().len() < expected.len() {
        assert!(began.elapsed() < LIMIT);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(*real.input.acts() == expected, "in another order");
    say.send(Command::End("done".into())).unwrap();
    viewer.await.unwrap();
    real.reason().await;
    let typed: i64 = sqlx::query_scalar(
        "select count(*) from remote_session_events where what = 'type_clipboard'",
    )
    .fetch_one(&real.bed.app.pool)
    .await
    .unwrap();
    assert_eq!(typed, 1);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn no_switch_outlives_its_session(pool: PgPool) {
    let real = Real::new(pool).await;
    let soon = Duration::from_secs(2);
    // Its viewer says goodbye.
    let options = real.start(&real.bed.server).await;
    let (say, _, _, viewer) = all_on(&real, options).await;
    say.send(Command::End("done".into())).unwrap();
    undone(&real.input, &real.held, soon).await;
    viewer.await.unwrap();
    real.reason().await;
    // Its viewer is killed.
    let options = real.start(&real.bed.server).await;
    let (_say, _, _, viewer) = all_on(&real, options).await;
    viewer.abort();
    undone(&real.input, &real.held, Duration::from_secs(10)).await;
    // Somebody ends it from the browser.
    real.reason().await;
    let options = real.start(&real.bed.server).await;
    let (_say, _, _, _viewer) = all_on(&real, options).await;
    real.policy.send_modify(|p| {
        if let Some(p) = p {
            p.remote_access = false;
        }
    });
    undone(&real.input, &real.held, soon).await;
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_killed_helper_leaves_nothing_on_and_the_next_takes_over(pool: PgPool) {
    let real = Real::new(pool).await;
    let options = real.start(&real.bed.server).await;
    let (say, seen, heard, viewer) = all_on(&real, options).await;
    say.send(Command::Show(showing(&[1]))).unwrap();
    seen.more(1).await;
    heard.lock().unwrap().clear();
    real.stage.kill_helper();
    undone(&real.input, &real.held, LIMIT).await;
    // Another one is there, with what the viewer had switched on.
    hears(&heard, Heard::On(SWITCHES.to_vec()), LIMIT).await;
    assert_eq!(is_on(&real.input, &real.held), [true; 3]);
    seen.more(1).await;
    say.send(Command::End("done".into())).unwrap();
    undone(&real.input, &real.held, LIMIT).await;
    viewer.await.unwrap();
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn an_agent_that_is_stopped_leaves_nothing_on(pool: PgPool) {
    let real = Real::new(pool).await;
    let options = real.start(&real.bed.server).await;
    let (_say, _, _, viewer) = all_on(&real, options).await;
    real.goes_down().await;
    undone(&real.input, &real.held, Duration::from_secs(2)).await;
    viewer.abort();
}

/// The device gives the server half a minute to come back, and so does this.
#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_server_that_is_gone_leaves_nothing_on(pool: PgPool) {
    let real = Real::new(pool).await;
    let line = Line::to(&real.bed.server).await;
    real.is_told_of(&line.address).await;
    let options = real.start(&real.bed.server).await;
    let (_say, _, _, viewer) = all_on(&real, options).await;
    // Nobody listens there.
    real.is_told_of("http://127.0.0.1:9").await;
    line.cut();
    let limit = wire::remote::AWAY_LIMIT + Duration::from_secs(10);
    undone(&real.input, &real.held, limit).await;
    viewer.abort();
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn switches_go_along_and_come_back(pool: PgPool) {
    let real = Real::new(pool).await;
    let line = Line::to(&real.bed.server).await;
    let options = real.start(&line.address).await;
    let (say, _, heard, viewer) = all_on(&real, options).await;
    // The viewer loses its connection for a moment, and is told how they are.
    line.cut();
    hears(&heard, Heard::On(SWITCHES.to_vec()), LIMIT).await;
    assert_eq!(is_on(&real.input, &real.held), [true; 3]);
    // The helper of another logon session takes them over.
    let (input, held) = (Recorder::default(), Held::default());
    held.get().cannot_cover = Some("too old".into());
    real.stage.all().push(PretendSession {
        about: LogonSession {
            id: 2,
            user: "ben".into(),
            console: false,
            active: true,
            unavailable: String::new(),
        },
        kit: Arc::new(Pretend {
            desk: Desk::of(&[(400, 200)]),
            input: input.clone(),
            held: held.clone(),
            clipboard: clipboard::Pretend::default(),
            has_no_encoder: false,
        }),
    });
    say.send(Command::Show(StartStream {
        windows_session: 2,
        ..StartStream::default()
    }))
    .unwrap();
    let on = vec![Switch::BlockInput, Switch::StayAwake];
    // Not what it cannot do, which it says.
    let cannot = Heard::Cannot(Switch::BlankScreens, "too old".into());
    hears(&heard, cannot, LIMIT).await;
    let began = Instant::now();
    while is_on(&input, &held) != [true, false, true] {
        assert!(began.elapsed() < LIMIT, "{:?}", is_on(&input, &held));
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    say.send(set(Switch::StayAwake, true)).unwrap();
    hears(&heard, Heard::On(on), LIMIT).await;
    undone(&real.input, &real.held, LIMIT).await;
    say.send(Command::End("done".into())).unwrap();
    undone(&input, &held, LIMIT).await;
    viewer.await.unwrap();
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn input_goes_to_the_display_it_is_meant_for(pool: PgPool) {
    let (real, desk) = Real::with_displays(pool, &[(320, 180), (400, 240)]).await;
    // Above the first one, and to its left.
    (desk.displays()[1].x, desk.displays()[1].y) = (-400, -240);
    let mut options = real.start(&real.bed.server).await;
    options.start = showing(&[]);
    let (say, pictures, _, viewer) = watch(options);
    pictures.more(2).await;
    for (display, x, y) in [(1, 5, 6), (2, 5, 6), (0, 7, 8), (9, 1, 1), (2, 399, 239)] {
        let tag = None;
        let moved = PointerMoved { display, x, y, tag };
        say.send(Command::Say(moved.into())).unwrap();
    }
    let expected = [(5, 6), (-395, -234), (7, 8), (-1, -1)];
    let expected = expected.map(|(x, y)| Act::Move { x, y });
    let until = Instant::now() + LIMIT;
    while real.input.acts().len() < expected.len() {
        assert!(Instant::now() < until, "{:?}", real.input.acts());
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(*real.input.acts(), expected);
    say.send(Command::End("done".into())).unwrap();
    viewer.await.unwrap();
}

/// A device whose first encoder breaks after some pictures.
struct Breaking(Pretend);

struct Broken(video::Plain, u32);

impl video::Encoder for Broken {
    fn codec(&self) -> video::Codec {
        video::Codec::Plain
    }

    fn name(&self) -> String {
        "Broken".into()
    }

    fn hardware(&self) -> bool {
        true
    }

    fn set_rate(&mut self, _: u32, _: u32) {}

    fn encode(
        &mut self,
        picture: &capture::Picture,
        key: bool,
    ) -> Result<video::Packet, video::Error> {
        self.1 += 1;
        if self.1 > 10 {
            return Err(video::Error("the driver went away".into()));
        }
        self.0.encode(picture, key)
    }
}

impl Kit for Breaking {
    fn displays(&self) -> Result<Vec<capture::Display>, capture::Error> {
        self.0.displays()
    }

    fn open(&self, display: u32) -> Result<Box<dyn capture::Source>, capture::Error> {
        self.0.open(display)
    }

    fn encoder(
        &self,
        settings: video::Settings,
        device: Option<&capture::Device>,
        software: bool,
        failed: &[String],
    ) -> Result<Box<dyn video::Encoder>, video::Error> {
        if failed.is_empty() {
            let plain = video::Plain::new(settings.width, settings.height);
            return Ok(Box::new(Broken(plain, 0)));
        }
        assert_eq!(failed, ["Broken"]);
        self.0.encoder(settings, device, software, failed)
    }

    fn input(&self) -> Box<dyn input::Input + Send> {
        self.0.input()
    }

    fn can_cover(&self) -> Result<(), String> {
        self.0.can_cover()
    }

    fn cover(&self, lost: Lost) -> Result<Box<dyn Send>, String> {
        self.0.cover(lost)
    }

    fn stay_awake(&self) -> Result<Box<dyn Send>, String> {
        self.0.stay_awake()
    }

    fn clipboard(&self, hear: Hear) -> Result<Box<dyn Clipboard>, String> {
        self.0.clipboard(hear)
    }
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn another_encoder_takes_over_from_one_that_breaks(pool: PgPool) {
    let input = Recorder::default();
    let kit = Breaking(Pretend {
        desk: Desk::of(&[(320, 180)]),
        input: input.clone(),
        held: Held::default(),
        clipboard: clipboard::Pretend::default(),
        has_no_encoder: false,
    });
    let real = Real::with(pool, kit, input).await;
    let options = real.start(&real.bed.server).await;
    let report = headless::view(options, 30, LIMIT).await;
    println!("{report}");
    assert_eq!((report.pictures, report.wrong, report.lost), (30, 0, 0));
    assert_eq!(report.stream.as_ref().unwrap().encoder, "None");
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn our_own_codec_takes_over_when_no_encoder_works(pool: PgPool) {
    let input = Recorder::default();
    // The first breaks each time, and there is no other.
    let kit = Breaking(Pretend {
        desk: Desk::of(&[(320, 180)]),
        input: input.clone(),
        held: Held::default(),
        clipboard: clipboard::Pretend::default(),
        has_no_encoder: true,
    });
    let real = Real::with(pool, kit, input).await;
    let options = real.start(&real.bed.server).await;
    let report = headless::view(options, 60, LIMIT).await;
    println!("{report}");
    assert_eq!((report.pictures, report.wrong, report.lost), (60, 0, 0));
    assert_eq!(report.stream.as_ref().unwrap().codec(), Codec::Tiles);
}

/// The system's own codecs behind the test pattern.
#[cfg(windows)]
struct Encoded(Pretend);

#[cfg(windows)]
impl Kit for Encoded {
    fn displays(&self) -> Result<Vec<capture::Display>, capture::Error> {
        self.0.displays()
    }

    fn open(&self, display: u32) -> Result<Box<dyn capture::Source>, capture::Error> {
        self.0.open(display)
    }

    fn encoder(
        &self,
        settings: video::Settings,
        device: Option<&capture::Device>,
        software: bool,
        failed: &[String],
    ) -> Result<Box<dyn video::Encoder>, video::Error> {
        video::encoder(settings, device, software, failed)
    }

    fn input(&self) -> Box<dyn input::Input + Send> {
        self.0.input()
    }

    fn can_cover(&self) -> Result<(), String> {
        self.0.can_cover()
    }

    fn cover(&self, lost: Lost) -> Result<Box<dyn Send>, String> {
        self.0.cover(lost)
    }

    fn stay_awake(&self) -> Result<Box<dyn Send>, String> {
        self.0.stay_awake()
    }

    fn clipboard(&self, hear: Hear) -> Result<Box<dyn Clipboard>, String> {
        self.0.clipboard(hear)
    }
}

#[cfg(windows)]
#[sqlx::test(migrator = "db::MIGRATOR")]
async fn pictures_go_through_the_system_s_own_codecs(pool: PgPool) {
    let input = Recorder::default();
    let kit = Encoded(Pretend {
        desk: Desk::of(&[(1280, 720)]),
        input: input.clone(),
        held: Held::default(),
        clipboard: clipboard::Pretend::default(),
        has_no_encoder: false,
    });
    let real = Real::with(pool, kit, input).await;
    for software in [true, false] {
        let mut options = real.start(&real.bed.server).await;
        options.start.software = software;
        let report = headless::view(options, 90, LIMIT).await;
        println!("{report}");
        assert_eq!((report.pictures, report.wrong, report.lost), (90, 0, 0));
        let stream = report.stream.as_ref().unwrap();
        assert!(!(software && stream.hardware));
        assert_eq!(stream.codec(), wire::remote::Codec::H264);
        real.reason().await;
        let mut busy = real.busy.subscribe();
        let idle = busy.wait_for(|b| !b);
        tokio::time::timeout(LIMIT, idle).await.unwrap().unwrap();
    }
}

/// This computer's screen, with input that is only written down.
#[cfg(windows)]
struct ThisScreen(Recorder);

#[cfg(windows)]
impl Kit for ThisScreen {
    fn displays(&self) -> Result<Vec<capture::Display>, capture::Error> {
        capture::displays()
    }

    fn open(&self, display: u32) -> Result<Box<dyn capture::Source>, capture::Error> {
        capture::open(display)
    }

    fn encoder(
        &self,
        settings: video::Settings,
        device: Option<&capture::Device>,
        software: bool,
        failed: &[String],
    ) -> Result<Box<dyn video::Encoder>, video::Error> {
        video::encoder(settings, device, software, failed)
    }

    fn input(&self) -> Box<dyn input::Input + Send> {
        Box::new(self.0.clone())
    }

    // Nothing happens to the computer this is measured on.
    fn can_cover(&self) -> Result<(), String> {
        Err("not while measuring".into())
    }

    fn cover(&self, _lost: Lost) -> Result<Box<dyn Send>, String> {
        self.can_cover().map(|()| Box::new(()) as Box<dyn Send>)
    }

    fn stay_awake(&self) -> Result<Box<dyn Send>, String> {
        Err("not while measuring".into())
    }

    fn clipboard(&self, _hear: Hear) -> Result<Box<dyn Clipboard>, String> {
        Err("not while measuring".into())
    }
}

/// Not a test: each quality in both codecs, with a pattern of which all moves
/// and with this computer's screen as it is.
#[cfg(windows)]
#[sqlx::test(migrator = "db::MIGRATOR")]
#[ignore = "measures"]
async fn measure_qualities(pool: PgPool) {
    let input = Recorder::default();
    let real = Real::with(pool, ThisScreen(input.clone()), input).await;
    real.goes_down().await;
    for (pattern, seconds) in [(true, 6), (false, 6)] {
        for quality in [Quality::Low, Quality::Medium, Quality::High] {
            for codec in [Codec::H264, Codec::Tiles] {
                // A pretended agent stays only so long.
                real.comes_up().await;
                let mut options = real.start(&real.bed.server).await;
                options.start = StartStream {
                    pattern,
                    pattern_width: 1920,
                    pattern_height: 1080,
                    quality: quality.into(),
                    codecs: vec![codec.into()],
                    ..StartStream::default()
                };
                let limit = Duration::from_secs(seconds);
                let report = headless::view(options, u64::MAX, limit).await;
                let what = if pattern { "pattern" } else { "screen" };
                println!("\n== {what}, {quality:?}, {codec:?}\n{report}");
                real.reason().await;
                real.goes_down().await;
            }
        }
    }
}

/// Not a test: from choosing a display or a logon session of this computer to
/// its first picture. The other session is a pretended one with the same
/// screen, so that the time Windows takes to start a helper is not in it.
#[cfg(windows)]
#[sqlx::test(migrator = "db::MIGRATOR")]
#[ignore = "measures"]
async fn measure_choosing(pool: PgPool) {
    let input = Recorder::default();
    let real = Real::with(pool, ThisScreen(input.clone()), input.clone()).await;
    real.stage.all().push(PretendSession {
        about: LogonSession {
            id: 2,
            user: "ben".into(),
            console: false,
            active: true,
            unavailable: String::new(),
        },
        kit: Arc::new(ThisScreen(input)),
    });
    let options = real.start(&real.bed.server).await;
    let (say, pictures, heard, viewer) = watch(options);
    let displays: Vec<u32> = capture::displays().unwrap().iter().map(|d| d.id).collect();
    let first = async |display: u32, start: StartStream, what: &str| {
        heard.lock().unwrap().clear();
        let began = Instant::now();
        say.send(Command::Show(start)).unwrap();
        // One of the stream before may still be on its way.
        let mut before = None;
        while before.is_none_or(|n| pictures.count(display) == n) {
            assert!(began.elapsed() < LIMIT, "{what} is not shown");
            tokio::time::sleep(Duration::from_millis(1)).await;
            let is_new = |h: &Heard| matches!(h, Heard::Stream(d, ..) if *d == display);
            if before.is_none() && heard.lock().unwrap().iter().any(is_new) {
                before = Some(pictures.count(display));
            }
        }
        println!("{what:<34} {:>6.0} ms", began.elapsed().as_secs_f64() * 1e3);
        tokio::time::sleep(Duration::from_secs(1)).await;
    };
    tokio::time::sleep(Duration::from_secs(1)).await;
    if let [one, two, ..] = displays[..] {
        for _ in 0..3 {
            first(two, showing(&[two]), "Another display").await;
            first(one, showing(&[one]), "Back to the first").await;
            first(
                two,
                showing(&[one, two]),
                "A second display beside the first",
            )
            .await;
            say.send(Command::Show(showing(&[one]))).unwrap();
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
    for session in [2, 0, 2, 0] {
        let start = StartStream {
            windows_session: session,
            ..showing(&displays[..1])
        };
        first(displays[0], start, "Another logon session").await;
    }
    say.send(Command::End("done".into())).unwrap();
    viewer.await.unwrap();
}

/// Not a test but how `just measure-remote` measures: how long the mouse and
/// the keyboard take to a device that shows a moving picture meanwhile, and
/// that writes down what it would do.
#[sqlx::test(migrator = "db::MIGRATOR")]
#[ignore = "measures"]
async fn measure_input(pool: PgPool) {
    const MOVES: u64 = 500;
    let real = Real::new(pool).await;
    let options = real.start(&real.bed.server).await;
    let (say, commands) = mpsc::unbounded_channel();
    let tell = say.clone();
    let made = Arc::new(Mutex::new(vec![0; 1]));
    let making = made.clone();
    tokio::spawn(async move {
        // The clocks are compared first.
        tokio::time::sleep(Duration::from_secs(2)).await;
        for number in 1..=MOVES {
            let now = session::timing::now_us();
            making.lock().unwrap().push(now);
            let tag = Some(InputTag { number, at_us: now });
            let moved = PointerMoved {
                display: 1,
                x: 5,
                y: 5,
                tag,
            };
            tell.send(Command::Say(moved.into())).unwrap();
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    let took = Mutex::new(Vec::new());
    let end = say.clone();
    headless::view_with(options, u64::MAX, LIMIT, say, commands, |event| {
        if let Event::InputDone(number, Some(at)) = event {
            let made = made.lock().unwrap()[usize::try_from(*number).unwrap()];
            took.lock().unwrap().push(at - made);
            if *number == MOVES {
                end.send(Command::End("done".into())).unwrap();
            }
        }
    })
    .await;
    let mut took = took.into_inner().unwrap();
    took.sort_unstable();
    let at = |of: usize| took[took.len() * of / 100];
    println!(
        "Input      {} us median, {} us for 95 of 100, {} us for 99, of {}",
        at(50),
        at(95),
        at(99),
        took.len()
    );
}

/// Not a test but how `just measure-remote` measures: the viewer's own
/// program, in its window, shows this computer's screen or, with
/// `OUTPOST_VIEWER_OPTIONS`, whatever they say; with `OUTPOST_LINE_MBITS` over
/// a line that carries no more than that; with `OUTPOST_DISPLAYS`, such as
/// `1920x1080,1920x1080`, displays of these sizes that show the pattern.
#[cfg(windows)]
#[sqlx::test(migrator = "db::MIGRATOR")]
#[ignore = "opens a window"]
async fn measure_the_viewer_s_window(pool: PgPool) {
    let program = std::env::var("OUTPOST_VIEWER").unwrap();
    let options = std::env::var("OUTPOST_VIEWER_OPTIONS").unwrap_or_default();
    let input = Recorder::default();
    capture::prepare();
    // Displays this computer does not have, each with the moving pattern.
    let real = match std::env::var("OUTPOST_DISPLAYS") {
        Ok(sizes) => {
            let size = |s: &str| {
                let (w, h) = s.split_once('x').unwrap();
                (w.parse().unwrap(), h.parse().unwrap())
            };
            let desk = Desk::of(&sizes.split(',').map(size).collect::<Vec<_>>());
            let pretend = Pretend {
                desk,
                input: input.clone(),
                held: Held::default(),
                clipboard: clipboard::Pretend::default(),
                has_no_encoder: false,
            };
            Real::with(pool, Encoded(pretend), input).await
        }
        Err(_) => Real::with(pool, ThisScreen(input.clone()), input).await,
    };
    let ticket = real.start(&real.bed.server).await.ticket;
    let line = match std::env::var("OUTPOST_LINE_MBITS") {
        Ok(rate) => {
            let rate = rate.parse::<u32>().unwrap() * 1_000_000;
            Some(Line::narrow(&real.bed.server, rate).await)
        }
        Err(_) => None,
    };
    let server = line.as_ref().map_or(&real.bed.server, |l| &l.address);
    let server = server.replacen("http://", "", 1);
    let status = tokio::process::Command::new(program)
        .arg(format!("outpost://session?server={server}&ticket={ticket}"))
        .args(options.split_whitespace())
        .kill_on_drop(true)
        .status()
        .await
        .unwrap();
    assert!(status.success());
    println!("{}", real.reason().await);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_device_that_restarts_comes_back_to_the_picture(pool: PgPool) {
    let real = Real::new(pool).await;
    let line = Line::to(&real.bed.server).await;
    let (say, pictures, heard, viewer) = watch(real.start(&line.address).await);
    hears(&heard, Heard::MayRestart(true), LIMIT).await;
    pictures.more(1).await;
    say.send(set(Switch::StayAwake, true)).unwrap();
    hears(&heard, Heard::On(vec![Switch::StayAwake]), LIMIT).await;
    say.send(Command::Restart(true)).unwrap();
    hears(&heard, Heard::Restarting, LIMIT).await;
    assert_eq!(real.stage.restarts().asked, [true]);
    // Nothing is left on by the agent that ends.
    undone(&real.input, &real.held, LIMIT).await;
    real.goes_down().await;
    // The viewer may be lost as well meanwhile.
    line.cut();
    hears(&heard, Heard::Restarting, LIMIT).await;
    assert!(real.is_waited_for().await);
    real.comes_up().await;
    hears(&heard, Heard::Stream(1, 320, 180), LIMIT).await;
    pictures.more(1).await;
    // As after any start: only the clipboard is shared.
    assert_eq!(is_on(&real.input, &real.held), [false; 3]);
    assert!(!real.is_waited_for().await);
    let events = real.events().await;
    let restart = events.iter().position(|w| w == "restart_safe_mode");
    let returned = events.iter().position(|w| w == "returned");
    assert!(restart.is_some() && restart < returned, "{events:?}");
    // And once more, normally.
    say.send(Command::Restart(false)).unwrap();
    hears(&heard, Heard::Restarting, LIMIT).await;
    real.goes_down().await;
    real.comes_up().await;
    hears(&heard, Heard::Stream(1, 320, 180), LIMIT).await;
    pictures.more(1).await;
    assert_eq!(real.stage.restarts().asked, [true, false]);
    say.send(Command::End("done".into())).unwrap();
    assert_eq!(viewer.await.unwrap().ended, "done");
    assert_eq!(real.reason().await, "done");
    let audited: i64 =
        sqlx::query_scalar("select count(*) from audit_log where action = 'remote.restart'")
            .fetch_one(&real.bed.app.pool)
            .await
            .unwrap();
    assert_eq!(audited, 2);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_device_that_does_not_return_ends_the_session(pool: PgPool) {
    let real = Real::new(pool).await;
    let (say, pictures, heard, viewer) = watch(real.start(&real.bed.server).await);
    pictures.more(1).await;
    say.send(Command::Restart(false)).unwrap();
    hears(&heard, Heard::Restarting, LIMIT).await;
    let since = Instant::now();
    real.goes_down().await;
    let why = "the device did not return";
    assert_eq!(viewer.await.unwrap().ended, why);
    assert!(since.elapsed() > Duration::from_secs(4));
    assert_eq!(real.reason().await, why);
    assert!(!real.is_waited_for().await);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_restart_that_is_refused_changes_nothing(pool: PgPool) {
    let real = Real::new(pool).await;
    let (say, pictures, heard, viewer) = watch(real.start(&real.bed.server).await);
    pictures.more(1).await;
    heard.lock().unwrap().clear();
    let refused = |why: &str| Heard::Notice(format!("The device was not restarted: {why}."));
    real.stage.restarts().refuse = Some("BitLocker is on".into());
    for _ in 0..2 {
        say.send(Command::Restart(true)).unwrap();
        hears(&heard, refused("BitLocker is on"), LIMIT).await;
        pictures.more(1).await;
    }
    // It goes on without beginning anew.
    let anew = |h: &Heard| matches!(h, Heard::Stream(..) | Heard::Restarting);
    assert!(!heard.lock().unwrap().iter().any(anew));
    assert!(real.stage.restarts().asked.is_empty());
    say.send(Command::End("done".into())).unwrap();
    let report = viewer.await.unwrap();
    assert_eq!((report.wrong, report.lost), (0, 0));
    let used = real.events().await;
    assert!(!used.iter().any(|w| w.starts_with("restart")), "{used:?}");
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn only_who_manages_devices_restarts_them(pool: PgPool) {
    let real = Real::new(pool).await;
    let acme = [real.bed.company.id.as_str()];
    let sam = real
        .bed
        .limited("sam@example.com", model::Role::Technician, &acme)
        .await;
    let options = real.start_as(&real.bed.server, &sam).await;
    // From now on they may connect, and no more.
    sqlx::query(
        "with r as (insert into roles (id, name, permissions)
                    values (gen_random_uuid(), 'Helper', '{remote.connect}') returning id)
         update users set role = 'custom', custom_role_id = r.id from r where email = $1",
    )
    .bind("sam@example.com")
    .execute(&real.bed.app.pool)
    .await
    .unwrap();
    let (say, pictures, heard, viewer) = watch(options);
    hears(&heard, Heard::MayRestart(false), LIMIT).await;
    pictures.more(1).await;
    // A viewer that asks all the same is told by the server.
    say.send(Command::Restart(false)).unwrap();
    let why = "The device was not restarted: you do not have the permission to restart devices.";
    hears(&heard, Heard::Notice(why.into()), LIMIT).await;
    pictures.more(1).await;
    assert!(real.stage.restarts().asked.is_empty());
    let audited = real.bed.actions().await;
    assert!(!audited.contains(&"remote.restart".to_owned()));
    say.send(Command::End("done".into())).unwrap();
    viewer.await.unwrap();
}

/// A viewer of two displays in Outpost's own codec, each looked at closely.
async fn in_our_own(real: &Real, options: Options, lacks: &str) {
    let mut options = options;
    options.start.all = true;
    let report = headless::view(options, 60, LIMIT).await;
    println!("{report}");
    // The numbers in them can be read, so they are what was captured.
    assert_eq!((report.pictures, report.wrong, report.lost), (60, 0, 0));
    assert_eq!(report.skipped, report.dropped);
    assert_eq!(report.displays.len(), 2);
    let stream = report.stream.unwrap();
    assert_eq!(stream.codec(), Codec::Tiles);
    assert!(report.notices.is_empty(), "{:?}", report.notices);
    assert_eq!(real.reason().await, "it has seen enough");
    let noted: (String, String) = sqlx::query_as(
        "select codec, lacks_h264 from remote_sessions order by created_at desc limit 1",
    )
    .fetch_one(&real.bed.app.pool)
    .await
    .unwrap();
    assert_eq!((noted.0.as_str(), noted.1.as_str()), ("tiles", lacks));
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_device_without_h264_uses_our_own_codec(pool: PgPool) {
    let sizes = [(320, 180), (400, 240)];
    let kit = Pretend {
        desk: Desk::of(&sizes),
        input: Recorder::default(),
        held: Held::default(),
        clipboard: clipboard::Pretend::default(),
        has_no_encoder: true,
    };
    let real = Real::with(pool, kit, Recorder::default()).await;
    let mut options = real.start(&real.bed.server).await;
    options.start.codecs = vec![Codec::H264.into(), Codec::Tiles.into()];
    in_our_own(&real, options, "device").await;
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_viewer_without_h264_is_sent_our_own_codec(pool: PgPool) {
    let sizes = [(320, 180), (400, 240)];
    let (real, _) = Real::with_displays(pool, &sizes).await;
    let mut options = real.start(&real.bed.server).await;
    options.start.codecs = vec![Codec::Tiles.into()];
    in_our_own(&real, options, "viewer").await;
}
