// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Files in whole remote desktop sessions, both ways.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::cast_precision_loss)]

mod common;
#[path = "common/remote.rs"]
mod remote_bed;

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use client::{Command, Event, Files, Going, Options, State, headless, headless::Report};
use input::below::Below;
use remote_bed::{LIMIT, Line, Real};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tokio::{sync::mpsc, time::Instant};
use wire::remote::{DropAsked, DropTarget, Existing, ListFolder, drop_target::Kind};

/// A folder at the device and one at the viewer.
struct Places {
    dir: tempfile::TempDir,
}

impl Places {
    fn new(real: &Real) -> Self {
        let dir = tempfile::tempdir().unwrap();
        for side in ["device", "viewer"] {
            fs::create_dir(dir.path().join(side)).unwrap();
        }
        real.stage.has_files_in(&dir.path().join("device"));
        Self { dir }
    }

    fn at(&self, path: &str) -> PathBuf {
        self.dir.path().join(path)
    }

    fn text(&self, path: &str) -> String {
        self.at(path).to_str().unwrap().to_owned()
    }

    fn write(&self, path: &str, bytes: &[u8]) {
        let path = self.at(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    /// Everything below, and what is in it.
    fn tree(&self, side: &str) -> BTreeMap<String, Option<Vec<u8>>> {
        let root = self.at(side);
        let mut all = BTreeMap::new();
        let mut left = vec![root.clone()];
        while let Some(folder) = left.pop() {
            for entry in fs::read_dir(folder).unwrap().flatten() {
                let path = entry.path();
                let name = path.strip_prefix(&root).unwrap().to_string_lossy();
                let is_folder = path.is_dir();
                let bytes = (!is_folder).then(|| fs::read(&path).unwrap());
                all.insert(name.replace('\\', "/"), bytes);
                if is_folder {
                    left.push(path);
                }
            }
        }
        all
    }

    fn some(&self, side: &str) {
        self.write(&format!("{side}/a/one.txt"), b"one");
        self.write(&format!("{side}/a/b/ünï cödé.txt"), b"two");
        self.write(&format!("{side}/a/b/large.bin"), &noise(5_000_000));
        fs::create_dir(self.at(side).join("a/empty")).unwrap();
        for i in 0..200 {
            self.write(&format!("{side}/a/many/{i}"), format!("{i}").as_bytes());
        }
    }
}

fn noise(size: usize) -> Vec<u8> {
    let mut x = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x.to_le_bytes()[0]
    };
    (0..size).map(|_| next()).collect()
}

/// A viewer whose transfers are followed.
struct Viewer {
    say: mpsc::UnboundedSender<Command>,
    joined: Arc<Mutex<u32>>,
    restarting: Arc<AtomicBool>,
    transfers: Arc<Mutex<BTreeMap<u64, client::Transfer>>>,
    heard: Arc<Mutex<Vec<Event>>>,
    runs: tokio::task::JoinHandle<Report>,
}

impl Viewer {
    async fn new(options: Options) -> Self {
        let (say, commands) = mpsc::unbounded_channel();
        let (joined, transfers, heard) = (Arc::default(), Arc::default(), Arc::default());
        let restarting = Arc::<AtomicBool>::default();
        let this = Self {
            say: say.clone(),
            restarting: Arc::clone(&restarting),
            joined: Arc::clone(&joined),
            transfers: Arc::clone(&transfers),
            heard: Arc::clone(&heard),
            runs: tokio::spawn(async move {
                let limit = LIMIT * 3;
                headless::view_with(options, u64::MAX, limit, say, commands, |e| match e {
                    Event::State(State::Joined) => *joined.lock().unwrap() += 1,
                    Event::Transfer(t) => {
                        transfers.lock().unwrap().insert(t.id, t.clone());
                    }
                    Event::Exists(_)
                    | Event::Folder(_)
                    | Event::FileFailed(_)
                    | Event::DropTarget(_) => {
                        heard.lock().unwrap().push(e.clone());
                    }
                    Event::Abilities(a) => assert!(a.files),
                    Event::State(State::Restarting) => restarting.store(true, Ordering::Relaxed),
                    Event::State(State::Ended(why)) => println!("ended: {why}"),
                    _ => {}
                })
                .await
            }),
        };
        this.until("joined", |v| *v.joined.lock().unwrap() > 0)
            .await;
        this
    }

    async fn until(&self, what: &str, is: impl Fn(&Self) -> bool) {
        let since = Instant::now();
        while !is(self) {
            let so_far = || format!("{:?}", self.transfers.lock().unwrap().values());
            assert!(since.elapsed() < LIMIT, "not {what}: {}", so_far());
            let over = self.runs.is_finished();
            assert!(!over, "it is over, and not {what}: {}", so_far());
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    fn files(&self, files: Files) {
        self.say.send(Command::Files(files)).unwrap();
    }

    fn is(&self, state: &Going) -> bool {
        let all = self.transfers.lock().unwrap();
        !all.is_empty() && all.values().all(|t| t.state == *state)
    }

    /// How much has come of all of them.
    fn bytes(&self) -> u64 {
        let all = self.transfers.lock().unwrap();
        let bytes = |t: &client::Transfer| t.progress.bytes.load(Ordering::Relaxed);
        all.values().map(bytes).sum()
    }

    async fn ends(self) -> Report {
        self.say.send(Command::End("done".into())).unwrap();
        self.runs.await.unwrap()
    }
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn folders_go_both_ways_and_arrive_as_they_are(pool: PgPool) {
    let real = Real::new(pool).await;
    let places = Places::new(&real);
    places.some("viewer");
    let viewer = Viewer::new(real.start(&real.bed.server).await).await;
    viewer.files(Files::Send(
        vec![places.at("viewer/a")],
        places.text("device"),
    ));
    viewer.until("sent", |v| v.is(&Going::Done)).await;
    assert_eq!(places.tree("device"), places.tree("viewer"));

    fs::create_dir(places.at("back")).unwrap();
    let sources = vec![places.text("device/a")];
    viewer.files(Files::Receive(sources, places.at("back")));
    viewer
        .until("back", |v| {
            v.transfers.lock().unwrap().len() == 2 && v.is(&Going::Done)
        })
        .await;
    assert_eq!(places.tree("back"), places.tree("viewer"));
    let report = viewer.ends().await;
    assert_eq!((report.wrong, report.lost), (0, 0));
}

impl Viewer {
    /// What the device says of a drop there, and how long that took.
    async fn drops(&self, request: u32, display: u32, x: u32, y: u32) -> (DropTarget, Duration) {
        let asked = DropAsked {
            request,
            display,
            x,
            y,
        };
        let began = Instant::now();
        self.say.send(Command::Say(asked.into())).unwrap();
        let answer = |v: &Self| {
            let heard = v.heard.lock().unwrap();
            heard.iter().find_map(|e| match e {
                Event::DropTarget(t) if t.request == request => Some(t.clone()),
                _ => None,
            })
        };
        self.until("answered", |v| answer(v).is_some()).await;
        (answer(self).unwrap(), began.elapsed())
    }
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn the_device_says_what_a_drop_is_dropped_onto(pool: PgPool) {
    let (real, _) = Real::with_displays(pool, &[(320, 180), (320, 180)]).await;
    let places = Places::new(&real);
    places.write("viewer/a.txt", b"dropped");
    let desktop = places.at("device");
    fs::create_dir(desktop.join("Reports")).unwrap();
    let there = desktop.clone();
    // The second display is to the right of the first.
    real.held.get().below = Some(Arc::new(move |x, y| match (x, y) {
        (0..320, 10) => Below::Desktop(there.clone()),
        (330, 20) => Below::Folder(there.join("Reports")),
        (_, 30) => {
            std::thread::sleep(Duration::from_millis(1500));
            Below::Desktop(there.clone())
        }
        _ => Below::Nowhere,
    }));
    let viewer = Viewer::new(real.start(&real.bed.server).await).await;
    let target = |request, kind: Kind, folder: &Path| DropTarget {
        request,
        kind: kind.into(),
        folder: folder.to_str().unwrap().into(),
    };
    let nothing = Path::new("");
    // Nobody can drop anything before there is a picture.
    let mut request = 10;
    while viewer.drops(request, 1, 5, 10).await.0.kind() == Kind::Nowhere {
        assert!(request < 200, "the displays are not known");
        tokio::time::sleep(Duration::from_millis(50)).await;
        request += 1;
    }
    let (said, _) = viewer.drops(1, 1, 5, 10).await;
    assert_eq!(said, target(1, Kind::Desktop, &desktop));
    let (said, _) = viewer.drops(2, 2, 10, 20).await;
    let reports = desktop.join("Reports");
    assert_eq!(said, target(2, Kind::Folder, &reports));
    let (said, _) = viewer.drops(3, 1, 5, 50).await;
    assert_eq!(said, target(3, Kind::Nowhere, nothing));
    let (said, _) = viewer.drops(4, 9, 5, 10).await;
    assert_eq!(said, target(4, Kind::Nowhere, nothing), "no such display");

    // One program there that does not answer holds up nobody else.
    let slow = viewer.drops(5, 1, 5, 30);
    let next = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        viewer.drops(6, 1, 5, 10).await
    };
    let ((slow, took), (said, quick)) = tokio::join!(slow, next);
    assert_eq!(slow, target(5, Kind::Desktop, &desktop));
    assert_eq!(said, target(6, Kind::Nowhere, nothing));
    assert!(took > Duration::from_secs(1) && quick < Duration::from_secs(1));

    // What is recorded of it is what is recorded of any transfer.
    let folder = reports.to_str().unwrap().to_owned();
    viewer.files(Files::Send(vec![places.at("viewer/a.txt")], folder.clone()));
    viewer.until("sent", |v| v.is(&Going::Done)).await;
    assert_eq!(fs::read(reports.join("a.txt")).unwrap(), b"dropped");
    viewer.ends().await;
    assert_eq!(real.reason().await, "done");
    assert_eq!(transfers(&real).await[0]["folder"], folder);
}

/// What the record has of the latest session's transfers.
async fn transfers(real: &Real) -> Vec<Value> {
    let session = real.session().await;
    let events = session["events"].as_array().unwrap().iter();
    let of = events.filter(|e| e["what"] == "transfer").map(|e| {
        let mut transfer = e["transfer"].clone();
        transfer["uri"] = json!(format!(
            "/api/v1/remote/sessions/{}/transfers/{}/files",
            session["id"].as_str().unwrap(),
            e["id"]
        ));
        transfer
    });
    of.collect()
}

/// What the audit log has of them.
async fn audited(pool: &PgPool) -> Vec<Value> {
    sqlx::query_scalar("select detail from audit_log where action = 'remote.transfer' order by id")
        .fetch_all(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn what_went_is_recorded_and_audited(pool: PgPool) {
    let real = Real::new(pool).await;
    let places = Places::new(&real);
    for i in 0..230 {
        places.write(
            &format!("viewer/many/{i:03}.txt"),
            format!("file {i}").as_bytes(),
        );
    }
    let viewer = Viewer::new(real.start(&real.bed.server).await).await;
    let many = vec![places.at("viewer/many")];
    viewer.files(Files::Send(many, places.text("device")));
    viewer.until("sent", |v| v.is(&Going::Done)).await;
    viewer.ends().await;
    assert_eq!(real.reason().await, "done");

    let all = transfers(&real).await;
    let [sent] = &all[..] else { panic!("{all:?}") };
    assert_eq!(sent["to_device"], true);
    assert_eq!(sent["folder"], places.text("device"));
    assert_eq!((&sent["files"], &sent["failed"]), (&json!(230), &json!(0)));
    assert_eq!(sent["ended"], "done");
    let mut found = BTreeMap::new();
    let mut after = json!(0);
    let mut pages = Vec::new();
    while !after.is_null() {
        let uri = format!("{}?after={after}", sent["uri"].as_str().unwrap());
        let (_, page) = real.bed.app.get_as(&uri, &real.bed.admin).await;
        let items = page["items"].as_array().unwrap();
        pages.push(items.len());
        for file in items {
            let path = PathBuf::from(file["path"].as_str().unwrap());
            let bytes = fs::read(&path).unwrap();
            let hash: String = Sha256::digest(&bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            assert_eq!(file["sha256"], hash);
            assert_eq!(file["size"], bytes.len());
            found.insert(path, ());
        }
        after = page["next"].clone();
    }
    assert_eq!((pages, found.len()), (vec![200, 30], 230));
    let log = audited(&real.bed.app.pool).await;
    assert_eq!(log.len(), 1);
    assert_eq!(
        (&log[0]["files"], &log[0]["bytes"]),
        (&json!(230), &sent["bytes"])
    );
    assert_eq!(log[0]["folder"], sent["folder"]);

    // The device is gone in the middle: what had arrived is told of.
    places.write("viewer/two/a.txt", b"first");
    places.write("viewer/two/b.bin", &noise(200_000_000));
    let viewer = Viewer::new(real.start(&real.bed.server).await).await;
    let two = vec![places.at("viewer/two")];
    viewer.files(Files::Send(two, places.text("device")));
    viewer.until("on its way", |v| v.bytes() > 20_000_000).await;
    real.goes_down().await;
    viewer.ends().await;
    real.reason().await;
    let all = transfers(&real).await;
    let [cut] = &all[..] else { panic!("{all:?}") };
    assert_eq!(cut["files"], 1);
    assert_ne!(cut["ended"], "done");
    assert_eq!(audited(&real.bed.app.pool).await.len(), 2);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_transfer_goes_on_after_a_lost_connection(pool: PgPool) {
    let real = Real::new(pool).await;
    let places = Places::new(&real);
    let line = Line::to(&real.bed.server).await;
    let viewer = Viewer::new(real.start(&line.address).await).await;
    for to_device in [true, false] {
        let (from, to) = if to_device {
            ("viewer", "device")
        } else {
            ("device/there", "back")
        };
        viewer.transfers.lock().unwrap().clear();
        fs::create_dir_all(places.at(to)).unwrap();
        places.write(&format!("{from}/large.bin"), &noise(12_000_000));
        places.write(&format!("{from}/small.txt"), b"small");
        let names = ["large.bin", "small.txt"].map(|n| format!("{from}/{n}"));
        viewer.files(if to_device {
            let sources = names.iter().map(|n| places.at(n)).collect();
            Files::Send(sources, places.text(to))
        } else {
            let sources = names.iter().map(|n| places.text(n)).collect();
            Files::Receive(sources, places.at(to))
        });
        for after in [2_000_000, 6_000_000] {
            viewer.until("so far", |v| v.bytes() > after).await;
            let joined = *viewer.joined.lock().unwrap();
            line.cut();
            viewer
                .until("back", |v| *v.joined.lock().unwrap() > joined)
                .await;
        }
        viewer.until("done", |v| v.is(&Going::Done)).await;
        for name in ["large.bin", "small.txt"] {
            let read = |side: &str| fs::read(places.at(side).join(name)).unwrap();
            assert!(read(from) == read(to), "{name} is another one");
        }
        let there = places.tree(to);
        assert!(there.keys().all(|n| !n.contains(".part")), "{to_device}");
    }
    assert!(viewer.heard.lock().unwrap().is_empty(), "nobody is asked");
    viewer.ends().await;
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_transfer_goes_on_after_a_restart(pool: PgPool) {
    let real = Real::new(pool).await;
    let places = Places::new(&real);
    // Far more than goes before the device is down, also on a busy computer.
    let large = noise(4_000_000).repeat(20);
    places.write("viewer/large.bin", &large);
    places.write("there/large.bin", &large);
    fs::create_dir_all(places.at("back")).unwrap();
    let viewer = Viewer::new(real.start(&real.bed.server).await).await;
    viewer.files(Files::Send(
        vec![places.at("viewer/large.bin")],
        places.text("device"),
    ));
    let source = vec![places.text("there/large.bin")];
    viewer.files(Files::Receive(source, places.at("back")));
    viewer
        .until("so far", |v| {
            let all = v.transfers.lock().unwrap();
            let far = |t: &client::Transfer| t.progress.bytes.load(Ordering::Relaxed) > 1_000_000;
            all.len() == 2 && all.values().all(far)
        })
        .await;
    let joined = *viewer.joined.lock().unwrap();
    viewer.say.send(Command::Restart(false)).unwrap();
    // Not before the device has said so: Windows gives it that long.
    viewer
        .until("restarting", |v| v.restarting.load(Ordering::Relaxed))
        .await;
    assert_eq!(real.stage.restarts().asked, [false]);
    real.goes_down().await;
    assert!(!viewer.is(&Going::Done), "it was done before");
    let parts = places.tree("device");
    assert!(
        parts.len() == 1,
        "what was there is kept: {:?}",
        parts.keys()
    );
    real.comes_up().await;
    viewer
        .until("back", |v| *v.joined.lock().unwrap() > joined)
        .await;
    viewer.until("done", |v| v.is(&Going::Done)).await;
    assert!(places.tree("device") == places.tree("viewer"));
    assert!(places.tree("back") == places.tree("there"));
    viewer.ends().await;
}

/// Total delay of the pictures at the median, in milliseconds, and how many
/// there were a second.
fn pace(report: &Report) -> (f64, f64) {
    let mut took: Vec<i64> = report.shown.iter().filter_map(|s| s.took()[6]).collect();
    took.sort_unstable();
    let median = took.get(took.len() / 2).copied().unwrap_or_default();
    let seconds = report.lasted_us.max(1) as f64 / 1e6;
    (median as f64 / 1e3, report.pictures as f64 / seconds)
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn pictures_go_first_on_a_narrow_line(pool: PgPool) {
    let real = Real::new(pool).await;
    let places = Places::new(&real);
    // More than this line carries while it is watched.
    places.write("device/large.bin", &noise(200_000_000));
    fs::create_dir_all(places.at("back")).unwrap();
    let line = Line::narrow(&real.bed.server, 200_000_000).await;
    let alone = headless::view(real.start(&line.address).await, 60, LIMIT).await;
    let viewer = Viewer::new(real.start(&line.address).await).await;
    let source = vec![places.text("device/large.bin")];
    viewer.files(Files::Receive(source, places.at("back")));
    tokio::time::sleep(Duration::from_secs(3)).await;
    let came = viewer.bytes();
    let beside = viewer.ends().await;
    let (alone, beside) = (pace(&alone), pace(&beside));
    println!("alone {alone:?}, beside {beside:?}, {came} bytes came");
    assert!(came > 1_000_000, "only {came} bytes came");
    // Loosely, as other tests run at the same time: `measure_files` says how
    // much it really is.
    assert!(beside.0 < alone.0 + 40.0, "{alone:?}, then {beside:?}");
    assert!(beside.1 > alone.1 * 0.6, "{alone:?}, then {beside:?}");
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn one_that_ends_for_good_leaves_nothing_behind(pool: PgPool) {
    let real = Real::new(pool).await;
    let places = Places::new(&real);
    places.write("viewer/large.bin", &noise(60_000_000));
    places.write("there/large.bin", &noise(60_000_000));
    let notes = [
        real.dir.path().join("transfers"),
        real.dir.path().join("viewer/transfers"),
    ];
    let is_empty = |folder: &Path| fs::read_dir(folder).is_ok_and(|mut f| f.next().is_none());
    for how in ["cancelled", "session", "device"] {
        let viewer = Viewer::new(real.start(&real.bed.server).await).await;
        fs::create_dir_all(places.at("back")).unwrap();
        viewer.files(Files::Send(
            vec![places.at("viewer/large.bin")],
            places.text("device"),
        ));
        let source = vec![places.text("there/large.bin")];
        viewer.files(Files::Receive(source, places.at("back")));
        viewer
            .until("on their way", |v| {
                let there = |side| places.tree(side).len() == 1;
                v.bytes() > 4_000_000 && there("device") && there("back")
            })
            .await;
        match how {
            "cancelled" => {
                let ids: Vec<u64> = viewer.transfers.lock().unwrap().keys().copied().collect();
                ids.iter().for_each(|id| viewer.files(Files::Cancel(*id)));
                viewer.until("cancelled", |v| v.is(&Going::Cancelled)).await;
                viewer
                    .until("gone", |_| is_empty(&places.at("device")))
                    .await;
                viewer.ends().await;
            }
            "session" => {
                viewer.ends().await;
            }
            // Its agent is gone all of a sudden, and the session with it.
            _ => {
                real.goes_down().await;
                viewer.ends().await;
            }
        }
        for _ in 0..200 {
            if is_empty(&places.at("device")) && notes.iter().all(|n| is_empty(n)) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        for side in ["device", "back"] {
            assert!(
                is_empty(&places.at(side)),
                "{how}: {:?}",
                places.tree(side).keys()
            );
        }
        assert!(notes.iter().all(|n| is_empty(n)), "{how}");
    }
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_file_that_is_there_is_not_replaced_unasked(pool: PgPool) {
    let real = Real::new(pool).await;
    let places = Places::new(&real);
    let viewer = Viewer::new(real.start(&real.bed.server).await).await;
    let answers = [Existing::Replace, Existing::KeepBoth, Existing::Skip];
    for to_device in [true, false] {
        let (from, to) = if to_device {
            ("viewer", "device/in")
        } else {
            ("device/from", "back")
        };
        for (i, existing) in answers.into_iter().enumerate() {
            let _ = fs::remove_dir_all(places.at(to));
            viewer.heard.lock().unwrap().clear();
            viewer.transfers.lock().unwrap().clear();
            places.write(&format!("{from}/f.txt"), b"new");
            places.write(&format!("{to}/f.txt"), b"old");
            let source = format!("{from}/f.txt");
            viewer.files(if to_device {
                Files::Send(vec![places.at(&source)], places.text(to))
            } else {
                Files::Receive(vec![places.text(&source)], places.at(to))
            });
            viewer
                .until("asked", |v| !v.heard.lock().unwrap().is_empty())
                .await;
            let Some(Event::Exists(exists)) = viewer.heard.lock().unwrap().pop() else {
                panic!("something else")
            };
            assert_eq!((exists.size, exists.new_size), (3, 3));
            assert_eq!(fs::read(places.at(to).join("f.txt")).unwrap(), b"old");
            viewer.files(Files::Decide {
                transfer: exists.transfer,
                index: exists.index,
                existing,
                all: i % 2 == 0,
            });
            viewer.until("done", |v| v.is(&Going::Done)).await;
            let there: Vec<(String, Vec<u8>)> = places
                .tree(to)
                .into_iter()
                .map(|(n, b)| (n, b.unwrap()))
                .collect();
            let file = |name: &str, text: &[u8]| (name.to_owned(), text.to_vec());
            let expected = match existing {
                Existing::Replace => vec![file("f.txt", b"new")],
                Existing::KeepBoth => vec![file("f (2).txt", b"new"), file("f.txt", b"old")],
                _ => vec![file("f.txt", b"old")],
            };
            assert_eq!(there, expected, "{existing:?}, to the device: {to_device}");
        }
    }
    viewer.ends().await;
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn the_device_s_folders_are_looked_through(pool: PgPool) {
    let real = Real::new(pool).await;
    let places = Places::new(&real);
    places.write("device/b.txt", b"12345");
    places.write("device/Folder/x", b"");
    places.write("device/a.txt", b"1");
    let viewer = Viewer::new(real.start(&real.bed.server).await).await;
    let list = async |request, path: &str, start| {
        viewer.heard.lock().unwrap().clear();
        let asked = ListFolder {
            request,
            path: path.into(),
            start,
        };
        viewer.say.send(Command::Say(asked.into())).unwrap();
        viewer
            .until("listed", |v| !v.heard.lock().unwrap().is_empty())
            .await;
        match viewer.heard.lock().unwrap().pop() {
            Some(Event::Folder(f)) => f,
            other => panic!("{other:?}"),
        }
    };
    let there = list(1, "", true).await;
    assert_eq!((there.request, there.last), (1, true));
    assert_eq!(there.path, places.text("device"));
    let entries: Vec<_> = there
        .entries
        .iter()
        .map(|e| (e.name.as_str(), e.folder, e.size))
        .collect();
    let expected = [
        ("Folder", true, 0),
        ("a.txt", false, 1),
        ("b.txt", false, 5),
    ];
    assert_eq!(entries, expected);
    let below = list(2, &there.entries[0].path, false).await;
    assert_eq!((below.entries.len(), &below.parent), (1, &there.path));
    let drives = list(3, "", false).await;
    assert_eq!(drives.entries[0].path, there.path);
    let missing = list(4, &places.text("nowhere"), false).await;
    assert_eq!(missing.trouble, "it is not there any more");
    viewer.ends().await;
}

/// Run with `just measure-files`: how fast files go beside the test pattern,
/// and what that does to the pictures.
#[sqlx::test(migrator = "db::MIGRATOR")]
#[ignore = "measures, and takes its time"]
async fn measure_files(pool: PgPool) {
    let setting = |name: &str, default: usize| {
        std::env::var(name).map_or(default, |v| v.parse().expect("a number"))
    };
    let megabytes = setting("OUTPOST_MEASURE_MB", 500);
    let small = setting("OUTPOST_MEASURE_FILES", 5_000);
    let real = Real::new(pool).await;
    let places = Places::new(&real);
    {
        let some = noise(1 << 20);
        let mut file = fs::File::create(places.at("viewer/large.bin")).unwrap();
        for _ in 0..megabytes {
            std::io::Write::write_all(&mut file, &some).unwrap();
        }
    }
    for i in 0..small {
        places.write(&format!("viewer/small/{}/{i}.txt", i / 100), &[b'a'; 4096]);
    }
    let alone = headless::view(real.start(&real.bed.server).await, 300, LIMIT).await;
    println!("--- without files\n{alone}");
    for what in ["large.bin", "small"] {
        for to_device in [true, false] {
            let viewer = Viewer::new(real.start(&real.bed.server).await).await;
            fs::create_dir_all(places.at("back")).unwrap();
            let since = Instant::now();
            viewer.files(if to_device {
                let source = places.at("viewer").join(what);
                Files::Send(vec![source], places.text("device"))
            } else {
                let source = places.at("device").join(what);
                Files::Receive(vec![source.to_str().unwrap().into()], places.at("back"))
            });
            while !viewer.is(&Going::Done) {
                assert!(!viewer.runs.is_finished(), "it took too long");
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            let took = since.elapsed().as_secs_f64();
            let report = viewer.ends().await;
            let size = if what == "small" {
                (small * 4096) >> 20
            } else {
                megabytes
            };
            let way = if to_device {
                "to the device"
            } else {
                "from it"
            };
            println!(
                "--- {what} {way}: {took:.1} s, {:.0} MB/s, {:.0} files/s\n{report}",
                size as f64 / took,
                if what == "small" {
                    small as f64 / took
                } else {
                    1.0 / took
                },
            );
        }
    }
}
