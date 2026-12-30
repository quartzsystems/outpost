// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Remote desktop sessions beside everything else: what each device sends
//! arrives at its viewer in order and as it was, soon, and no RMM agent
//! notices. In some of them a large file is on its way as well.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::json;
use session::bulk::Window;
use signing::Role;
use sim::{
    Device, Machine,
    remote::{DeviceSide, Viewer, ticket_in},
};
use tokio::{
    task::{JoinSet, spawn_blocking},
    time::{Instant, MissedTickBehavior, interval, sleep, sleep_until},
};
use wire::{
    Message as _,
    remote::{
        BulkSeen, DeviceMessage, FileMoved, FilePiece, FramePart, FrameSeen, FrameTimes, Happened,
        TransferMoved, ViewerMessage, What, device_message, viewer_message,
    },
};

use crate::{Outcome, Until, admin::Admin, check, connect, enroll, lock, memory, shown_online};

const SESSIONS: u32 = 50;
/// So many of them show two displays at once, each like the others' one.
const WITH_TWO: u32 = 20;
const DISPLAYS: u32 = SESSIONS + WITH_TWO;
const FRAMES_PER_SECOND: u32 = 60;
/// 5 Mbit/s for a display.
const FRAME_BYTES: usize = 5_000_000 / 8 / FRAMES_PER_SECOND as usize;
/// Every so many frames there is one as large as a whole picture.
const LARGE_EVERY: u64 = 600;
const LARGE_BYTES: usize = 200_000;
/// What the way through the server may take, for 95 of 100 frames. The
/// sessions, their encryption and the agents run on the same computer.
const THROUGH: Duration = Duration::from_millis(20);
/// By how much more memory the server may use than when all had begun.
const GROWN: u64 = 32 << 20;
/// In so many sessions a file goes to the viewer, all at the same time.
const WITH_FILE: u32 = 10;
const FILE_BYTES: u64 = 200_000_000;
const JOINED_WITHIN: Duration = Duration::from_secs(20);

/// How many displays session `n` shows.
fn displays(n: u32) -> u32 {
    if n < WITH_TWO { 2 } else { 1 }
}

/// Whose frame `number` of session `n` is: they take turns.
fn display(n: u32, number: u64) -> u32 {
    let turn = (number + 1) % u64::from(displays(n));
    u32::try_from(turn).unwrap_or(0) + 1
}

/// What frame `number` of session `n` has in it.
fn frame(n: u32, number: u64) -> Vec<u8> {
    let bytes = if number.is_multiple_of(LARGE_EVERY) {
        LARGE_BYTES
    } else {
        FRAME_BYTES
    };
    let start = u64::from(n) * 101 + number * 13;
    (0..bytes as u64)
        .map(|i| ((start + i * 31) % 251) as u8)
        .collect()
}

/// Whether a file goes along in session `n`: in some with two displays and in
/// some with one.
fn has_file(n: u32) -> bool {
    n.is_multiple_of(SESSIONS / WITH_FILE)
}

/// What is in the file from `offset` on.
fn piece(n: u32, offset: u64, bytes: usize) -> Vec<u8> {
    let start = u64::from(n) + offset;
    (start..start + bytes as u64)
        .map(|i| (i % 249) as u8)
        .collect()
}

/// What came of one session.
#[derive(Default)]
struct Went {
    n: u32,
    /// How much of the file has come, and when the first and the last of it.
    file: u64,
    file_took: Option<(Instant, Instant)>,
    /// As `through`, of the frames that came meanwhile.
    beside: Vec<i64>,
    id: String,
    device: String,
    frames: u64,
    bytes: u64,
    /// Microseconds from being sent to having arrived, for each frame.
    through: Vec<i64>,
}

fn other(e: impl std::fmt::Display) -> sim::Error {
    sim::Error::Other(e.to_string())
}

fn now_us(began: Instant) -> i64 {
    i64::try_from(began.elapsed().as_micros()).unwrap_or(i64::MAX)
}

/// Sends one frame, in parts.
async fn say(side: &mut DeviceSide, n: u32, number: u64, began: Instant) -> Result<(), sim::Error> {
    let data = frame(n, number);
    let sent_us = now_us(began);
    let mut offset = 0;
    for part in data.chunks(wire::remote::MAX_PART_BYTES) {
        let last = offset + part.len() == data.len();
        let part = FramePart {
            display: display(n, number),
            number,
            offset: u32::try_from(offset).unwrap_or(0),
            size: u32::try_from(data.len()).unwrap_or(0),
            key: data.len() == LARGE_BYTES,
            data: part.to_vec().into(),
            times: last.then(|| FrameTimes {
                sent_us,
                ..FrameTimes::default()
            }),
        };
        offset += part.data.len();
        side.link.seal(&DeviceMessage::from(part)).await?;
    }
    Ok(())
}

/// What the agent tells the server of the file.
fn moved(n: u32) -> [Happened; 2] {
    let file = FileMoved {
        path: format!("C:\\Files\\{n}.bin"),
        size: FILE_BYTES,
        sha256: vec![7; 32],
        transfer: 1,
        ..FileMoved::default()
    };
    let transfer = TransferMoved {
        folder: "C:\\Files".into(),
        files: 1,
        bytes: FILE_BYTES,
        ended: "done".into(),
        transfer: 1,
        ..TransferMoved::default()
    };
    [
        Happened {
            what: What::File.into(),
            file: Some(file),
            ..Happened::default()
        },
        Happened {
            what: What::Transfer.into(),
            transfer: Some(transfer),
            ..Happened::default()
        },
    ]
}

/// The device: a frame of every display at every tick, until then. Returns how many, and how
/// many of them the viewer said it had seen. Behind them goes the file, from a third of the
/// time on, as an agent sends it.
async fn send(
    mut side: DeviceSide,
    n: u32,
    began: Instant,
    until: Instant,
) -> Result<(DeviceSide, u64, u64), sim::Error> {
    let mut tick = interval(Duration::from_secs(1) / FRAMES_PER_SECOND);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let (mut sent, mut seen) = (0, 0);
    let (mut window, mut file) = (Window::default(), 0);
    let file_from = began + (until - began) / 3;
    loop {
        let left = if has_file(n) { FILE_BYTES - file } else { 0 };
        let room = window.room().filter(|_| left > 0).map(|r| {
            let left = usize::try_from(left).unwrap_or(usize::MAX);
            r.min(left)
        });
        tokio::select! {
            biased;
            _ = tick.tick(), if Instant::now() < until => {
                for _ in 0..displays(n) {
                    sent += 1;
                    say(&mut side, n, sent, began).await?;
                }
            }
            message = side.link.opened() => {
                let message = ViewerMessage::decode(&*message?).map_err(other)?;
                if let Some(viewer_message::Body::BulkSeen(b)) = &message.body {
                    window.seen(b.bytes, now_us(began));
                }
                if let Some(viewer_message::Body::FrameSeen(f)) = message.body {
                    if f.number != seen + 1 {
                        return Err(other("what the viewer has seen is out of order"));
                    }
                    seen = f.number;
                }
            }
            () = sleep_until(file_from), if room.is_some() => {
                let bytes = room.unwrap_or(0);
                let message = DeviceMessage::from(FilePiece {
                    transfer: 1,
                    index: 0,
                    offset: file,
                    data: piece(n, file, bytes).into(),
                });
                window.sent(message.bulk_bytes(), now_us(began));
                side.link.seal(&message).await?;
                file += bytes as u64;
                if file == FILE_BYTES {
                    for happened in moved(n) {
                        side.link.say(happened).await?;
                    }
                }
            }
            () = sleep_until(until + Duration::from_secs(10)) => return Ok((side, sent, seen)),
        }
        if Instant::now() >= until && seen == sent {
            return Ok((side, sent, seen));
        }
    }
}

/// The viewer: compares every frame with what it should be.
async fn receive(
    viewer: &mut Viewer,
    n: u32,
    began: Instant,
    went: &mut Went,
) -> Result<(), sim::Error> {
    let mut data = Vec::new();
    let mut seen = BulkSeen::default();
    loop {
        let message = viewer.link.opened().await?;
        let message = DeviceMessage::decode(&*message).map_err(other)?;
        seen.bytes += message.bulk_bytes();
        if let Some(device_message::Body::FilePiece(p)) = &message.body {
            if p.offset != went.file || p.data[..] != piece(n, p.offset, p.data.len()) {
                return Err(other("the file is not as it was"));
            }
            went.file += p.data.len() as u64;
            went.bytes += p.data.len() as u64;
            let now = Instant::now();
            went.file_took.get_or_insert((now, now)).1 = now;
            viewer.link.seal(&ViewerMessage::from(seen)).await?;
            continue;
        }
        let Some(device_message::Body::FramePart(part)) = message.body else {
            continue;
        };
        if part.number != went.frames + 1 || part.offset as usize != data.len() {
            return Err(other("a part is out of order"));
        }
        if part.display != display(n, part.number) {
            return Err(other("a frame is another display's"));
        }
        data.extend_from_slice(&part.data);
        let Some(times) = part.times else { continue };
        let took = now_us(began) - times.sent_us;
        went.through.push(took);
        if went.file > 0 && went.file < FILE_BYTES {
            went.beside.push(took);
        }
        if data != frame(n, part.number) {
            return Err(other("a frame is not as it was"));
        }
        went.frames += 1;
        went.bytes += data.len() as u64;
        data.clear();
        let seen = FrameSeen {
            display: part.display,
            number: part.number,
        };
        viewer.link.seal(&ViewerMessage::from(seen)).await?;
    }
}

/// One session, from the click until its viewer leaves.
async fn session(
    admin: Admin,
    server: String,
    device: Device,
    n: u32,
    time: Duration,
    joined: Arc<Mutex<Vec<Instant>>>,
) -> Outcome<Went> {
    let mut connection = device.connect(Role::Remote).await?;
    let new = {
        let path = format!("/remote/devices/{}/sessions", device.id);
        spawn_blocking(move || admin.send("POST", &path, &json!({}))).await??
    };
    let link = new["link"].as_str().ok_or("no link")?;
    let mut viewer = Viewer::open(&server, ticket_in(link)).await?;
    let order = connection.next_order(JOINED_WITHIN).await?;
    let mut side = device.join(order).await?;
    tokio::try_join!(viewer.joined(), side.link.joined())?;
    lock(&joined).push(Instant::now());
    // As the agent does beside its sessions.
    let until = Instant::now() + time + Duration::from_secs(30);
    let standing = tokio::spawn(async move { connection.stay(until).await });
    let mut went = Went {
        n,
        id: new["id"].as_str().ok_or("no id")?.to_owned(),
        device: device.id.clone(),
        ..Went::default()
    };
    let began = Instant::now();
    let (side, sent, seen) = tokio::select! {
        sent = send(side, n, began, began + time) => sent?,
        failed = receive(&mut viewer, n, began, &mut went) => {
            failed?;
            return Err("the viewer stopped".into());
        }
    };
    if (sent, sent) != (seen, went.frames) {
        return Err(format!("{sent} frames sent, {} arrived", went.frames).into());
    }
    if has_file(n) && went.file != FILE_BYTES {
        return Err(format!("{} bytes of the file arrived", went.file).into());
    }
    if standing.is_finished() {
        standing.await??;
        return Err("the agent's own connection ended".into());
    }
    drop((viewer, side));
    standing.abort();
    Ok(went)
}

/// So many of 100 took no longer than this.
fn percentile(sorted: &[i64], of: usize) -> u64 {
    let at = sorted.get(sorted.len() * of / 100).copied();
    u64::try_from(at.unwrap_or(0)).unwrap_or(0)
}

/// The most the server uses from now on.
fn watch_memory() -> (Arc<Mutex<Option<u64>>>, tokio::task::JoinHandle<()>) {
    let most = Arc::new(Mutex::new(memory()));
    let into = most.clone();
    let watching = tokio::spawn(async move {
        loop {
            let now = memory();
            {
                let mut most = lock(&into);
                *most = (*most).max(now);
            }
            sleep(Duration::from_millis(250)).await;
        }
    });
    (most, watching)
}

/// Whether the server's records say what was sent.
fn recorded(admin: &Admin, went: &[Went]) -> Outcome<bool> {
    let mut wrong = 0;
    for w in went {
        let list = admin.get(&format!("/remote/devices/{}/sessions", w.device))?;
        let items = list["items"].as_array().ok_or("no sessions")?;
        let kept = items.iter().find(|i| i["id"] == w.id.as_str());
        let bytes = kept.and_then(|i| i["bytes_to_viewer"].as_u64());
        // What is sealed is a little more than what is in it.
        let mut right = bytes.is_some_and(|b| b >= w.bytes && b <= w.bytes / 100 * 103);
        if has_file(w.n) {
            let session = admin.get(&format!("/remote/sessions/{}", w.id))?;
            let events = session["events"].as_array().ok_or("no events")?;
            let sizes: Vec<_> = events
                .iter()
                .filter_map(|e| e["transfer"]["bytes"].as_u64())
                .collect();
            right &= sizes == [FILE_BYTES];
        }
        wrong += usize::from(!right);
    }
    Ok(check(
        "each session is on record with what it sent",
        wrong == 0,
        &format!("{wrong} are not"),
    ))
}

pub async fn run(
    server: &str,
    email: &str,
    password: &str,
    count: u32,
    time: Duration,
) -> Outcome<bool> {
    let (admin, token, seen) = {
        let (server, email, password) = (server.to_owned(), email.to_owned(), password.to_owned());
        spawn_blocking(move || -> Outcome<_> {
            let admin = Admin::sign_in(&server, &email, &password)?;
            let (token, seen) = (admin.token()?, admin.watch()?);
            Ok((admin, token, seen))
        })
        .await??
    };
    let mut met = true;
    let agents = enroll(server, &token, count, Machine::number).await?;
    let hosts = enroll(server, &token, SESSIONS, |n| {
        Machine::windows(1_000_000 + n)
    })
    .await?;
    let until = Until::Time(Instant::now() + time + Duration::from_secs(90));
    let working = connect(agents, until, &mut met).await;
    sleep(Duration::from_secs(2)).await;
    met &= shown_online(&working.welcomed, &lock(&seen), 1);
    lock(&seen).offline.clear();

    let before = memory();
    let joined = Arc::new(Mutex::new(Vec::new()));
    let mut sessions = JoinSet::new();
    for (n, agent) in (0..).zip(hosts) {
        let (admin, server, joined) = (admin.clone(), server.to_owned(), joined.clone());
        sessions.spawn(session(admin, server, agent.device, n, time, joined));
    }
    sleep(Duration::from_secs(30).min(time / 4)).await;
    let begun = memory();
    let (most, watching) = watch_memory();
    let (mut went, mut failed) = (Vec::new(), Vec::new());
    while let Some(one) = sessions.join_next().await {
        match one? {
            Ok(w) => went.push(w),
            Err(e) => failed.push(e.to_string()),
        }
    }
    watching.abort();

    let bytes: u64 = went.iter().map(|w| w.bytes - w.file).sum();
    let frames: u64 = went.iter().map(|w| w.frames).sum();
    let rate = |of: f64| of / time.as_secs_f64() / f64::from(DISPLAYS);
    #[allow(clippy::cast_precision_loss)]
    let (megabits, pace) = (rate(bytes as f64 * 8.0 / 1e6), rate(frames as f64));
    met &= check(
        "every frame of 50 sessions, 20 with two displays, arrives in order and as it was",
        failed.is_empty() && went.len() == SESSIONS as usize,
        &format!(
            "{frames} frames, {} sessions failed, {} joined",
            failed.len(),
            lock(&joined).len()
        ),
    );
    if let Some(e) = failed.first() {
        println!("     the first failure: {e}");
    }
    met &= check(
        "each display at 5 Mbit/s",
        megabits >= 4.75,
        &format!("{megabits:.2} Mbit/s, {pace:.1} frames a second"),
    );
    let mut through: Vec<i64> = went.iter().flat_map(|w| w.through.clone()).collect();
    through.sort_unstable();
    let late = Duration::from_micros(percentile(&through, 95));
    met &= check(
        "95 of 100 are through the server within 20 ms",
        !through.is_empty() && late <= THROUGH,
        &format!(
            "{:?} for half of them, {late:?} for 95, {:?} for 99 of 100",
            Duration::from_micros(percentile(&through, 50)),
            Duration::from_micros(percentile(&through, 99)),
        ),
    );
    let mut beside: Vec<i64> = went.iter().flat_map(|w| w.beside.clone()).collect();
    beside.sort_unstable();
    let took = went.iter().filter_map(|w| w.file_took);
    let slowest = took.map(|(from, to)| to - from).max().unwrap_or_default();
    met &= check(
        "a file of 200 MB beside 10 of the sessions arrives as it was",
        went.iter().filter(|w| w.file == FILE_BYTES).count() == WITH_FILE as usize,
        &format!(
            "within {slowest:.1?}; meanwhile {:?} for half of the frames, {:?} for 95 of 100",
            Duration::from_micros(percentile(&beside, 50)),
            Duration::from_micros(percentile(&beside, 95)),
        ),
    );
    if let (Some(before), Some(begun), Some(most)) = (before, begun, *lock(&most)) {
        met &= check(
            "the server's memory stays flat meanwhile",
            most <= begun + GROWN,
            &format!(
                "{} MB before, {} MB once all had begun, {} MB at most",
                before >> 20,
                begun >> 20,
                most >> 20
            ),
        );
    } else {
        println!("     the server's memory cannot be told here");
    }
    // The records are written once the viewers' places have been given up.
    let left = working
        .done("no RMM agent lost its connection", &mut met)
        .await?;
    let offline = {
        let seen = lock(&seen);
        left.iter()
            .filter(|(a, _)| seen.offline.contains_key(&a.device.id))
            .count()
    };
    met &= check(
        "no RMM agent missed a heartbeat",
        offline == 0,
        &format!("{offline} were shown offline"),
    );
    met &= spawn_blocking(move || recorded(&admin, &went)).await??;
    Ok(met)
}
