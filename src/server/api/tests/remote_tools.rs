// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What a technician uses in a session beside the picture and files, from one
//! end to the other.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;
#[path = "common/remote.rs"]
mod remote_bed;

use std::{
    fs,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::http::{Method, StatusCode};
use capture::{Bitmap, Change, Source, pattern::Pattern};
use client::{Command, Event, Options, State, headless, headless::Report};
use input::{
    Act,
    sign_in::{Field, Prompt},
};
use outpost_remote_agent::{Missing, Printed, Seen};
use remote_bed::{LIMIT, Line, Real};
use sqlx::PgPool;
use tokio::{sync::mpsc, time::Instant};
use wire::remote::{
    ForgetCredentials, ScreenshotWanted, SendCredentials, SetSwitch, SoundPart, StartStream,
    StoreCredentials, Switch, ViewerMessage, blob_part::Kind,
};

/// A viewer that keeps what it hears, but for pictures.
struct Viewer {
    say: mpsc::UnboundedSender<Command>,
    heard: Arc<Mutex<Vec<Event>>>,
    runs: tokio::task::JoinHandle<Report>,
}

impl Viewer {
    async fn new(options: Options) -> Self {
        let (say, commands) = mpsc::unbounded_channel();
        let heard: Arc<Mutex<Vec<Event>>> = Arc::default();
        let (ours, keeps) = (say.clone(), heard.clone());
        let runs = tokio::spawn(async move {
            headless::view_with(options, u64::MAX, LIMIT * 3, say, commands, |e| {
                if !matches!(e, Event::Picture(_)) {
                    keeps.lock().unwrap().push(e.clone());
                }
            })
            .await
        });
        let this = Self {
            say: ours,
            heard,
            runs,
        };
        this.hears("the device", |e| {
            matches!(e, Event::State(State::Joined)).then_some(())
        })
        .await;
        this
    }

    /// Waits for something, and forgets what was heard until then.
    async fn hears<T>(&self, what: &str, is: impl Fn(&Event) -> Option<T>) -> T {
        let since = Instant::now();
        loop {
            {
                let mut heard = self.heard.lock().unwrap();
                let found = heard
                    .iter()
                    .enumerate()
                    .find_map(|(i, e)| Some((i, is(e)?)));
                if let Some((i, found)) = found {
                    heard.drain(..=i);
                    return found;
                }
                assert!(since.elapsed() < LIMIT, "not {what}: {heard:?}");
            }
            assert!(!self.runs.is_finished(), "it is over, and not {what}");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    fn says(&self, message: impl Into<ViewerMessage>) {
        self.say.send(Command::Say(message.into())).unwrap();
    }

    /// Whether credentials are stored, as the device says next, and what went
    /// wrong.
    async fn credentials(&self) -> (bool, String) {
        let state = self.hears("the credentials", |e| match e {
            Event::Credentials(state) => Some((state.stored, state.trouble.clone())),
            _ => None,
        });
        state.await
    }

    fn switches(&self, switch: Switch, on: bool) {
        let switch = switch.into();
        self.says(SetSwitch { switch, on });
    }

    /// Until the device says that it is so.
    async fn is(&self, switch: Switch, on: bool) {
        self.hears("the switch", |e| match e {
            Event::Switches(all) => all
                .iter()
                .any(|s| s.switch() == switch && s.on == on)
                .then_some(()),
            _ => None,
        })
        .await;
    }

    async fn sound(&self) -> SoundPart {
        self.hears("any sound", |e| match e {
            Event::Sound(part) => Some(part.clone()),
            _ => None,
        })
        .await
    }

    /// The next thing of this kind that arrives whole.
    async fn whole(&self, kind: Kind) -> session::blob::Blob {
        self.hears("something whole", |e| match e {
            Event::Blob(blob) if blob.kind == kind => Some(blob.clone()),
            _ => None,
        })
        .await
    }

    async fn ends(self) -> Report {
        self.say.send(Command::End("done".into())).unwrap();
        self.runs.await.unwrap()
    }
}

fn typed(acts: &[Act]) -> String {
    let typed = acts.iter().filter_map(|a| match a {
        Act::Type(c) => Some(*c),
        _ => None,
    });
    typed.collect()
}

/// Everything there is in the database, as text.
async fn all_rows(pool: &PgPool) -> String {
    let tables: Vec<String> = sqlx::query_scalar(
        "select format('%I.%I', schemaname, tablename) from pg_tables
         where schemaname not in ('pg_catalog', 'information_schema')",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let mut all = String::new();
    for table in tables {
        let rows = format!("select coalesce(string_agg(t::text, ' '), '') from {table} t");
        let rows: String = sqlx::query_scalar(sqlx::AssertSqlSafe(rows))
            .fetch_one(pool)
            .await
            .unwrap();
        all.push_str(&rows);
    }
    all
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn credentials_stay_on_the_device_for_whoever_stored_them(pool: PgPool) {
    const PASSWORD: &str = "correct horse battery";
    let real = Real::new(pool).await;
    let line = Line::to(&real.bed.server).await;
    let viewer = Viewer::new(real.start(&line.address).await).await;
    assert_eq!(viewer.credentials().await, (false, String::new()));
    viewer.says(SendCredentials {});
    assert_eq!(
        viewer.credentials().await,
        (false, "none are stored".into())
    );
    viewer.says(StoreCredentials {
        user: "admin".into(),
        password: PASSWORD.into(),
        domain: "HOME".into(),
    });
    assert_eq!(viewer.credentials().await, (true, String::new()));

    // Each goes where the screen asks for it.
    real.held.get().asks.lock().unwrap().prompts = vec![Prompt::Asks {
        name: true,
        at_sign_in: true,
    }];
    viewer.says(SendCredentials {});
    assert_eq!(viewer.credentials().await, (true, String::new()));
    let since = Instant::now();
    while !typed(&real.input.acts()).ends_with('\n') {
        assert!(since.elapsed() < LIMIT, "{:?}", real.input.acts());
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let focused = real.held.get().asks.lock().unwrap().focused.clone();
    let [(Field::Name, _), (Field::Password, at)] = focused[..] else {
        panic!("{focused:?}")
    };
    {
        let acts = real.input.acts();
        assert_eq!(typed(&acts[..at]), "HOME\\admin");
        assert_eq!(typed(&acts[at..]), format!("{PASSWORD}\n"));
    }
    viewer.ends().await;

    // Whoever else connects has none.
    let acme = [real.bed.company.id.as_str()];
    let bed = &real.bed;
    let sam = bed.limited("sam@example.com", model::Role::Technician, &acme);
    let options = real.start_as(&line.address, &sam.await).await;
    let viewer = Viewer::new(options).await;
    assert_eq!(viewer.credentials().await, (false, String::new()));
    viewer.says(SendCredentials {});
    assert_eq!(
        viewer.credentials().await,
        (false, "none are stored".into())
    );
    viewer.says(ForgetCredentials {});
    assert_eq!(viewer.credentials().await, (false, String::new()));
    viewer.ends().await;

    // They are neither on the server nor to be read on the way or the disk.
    assert!(!line.heard(PASSWORD.as_bytes()));
    assert!(!all_rows(&real.bed.app.pool).await.contains(PASSWORD));
    let folder = real.dir.path().join("credentials");
    let files: Vec<_> = fs::read_dir(&folder).unwrap().flatten().collect();
    assert_eq!(files.len(), 1);
    let kept = fs::read(files[0].path()).unwrap();
    assert!(!kept.windows(7).any(|w| w == b"correct"));

    // The first one still has them, in another session, and forgets them.
    let viewer = Viewer::new(real.start(&line.address).await).await;
    assert_eq!(viewer.credentials().await, (true, String::new()));
    viewer.says(ForgetCredentials {});
    assert_eq!(viewer.credentials().await, (false, String::new()));
    viewer.says(StoreCredentials {
        user: "admin".into(),
        password: PASSWORD.into(),
        domain: String::new(),
    });
    assert_eq!(viewer.credentials().await, (true, String::new()));
    viewer.ends().await;
    let names = [
        "credentials_stored",
        "credentials_sent",
        "credentials_forgotten",
        "credentials_forgotten",
        "credentials_stored",
    ];
    real.reason().await;
    let events = real.events().await;
    let events: Vec<_> = events.iter().filter(|e| e.starts_with("cred")).collect();
    assert_eq!(events, names);
    // Archiving the device takes them away.
    real.revoked.send_replace(true);
    let since = Instant::now();
    while folder.exists() {
        assert!(since.elapsed() < LIMIT, "they are still there");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// The pattern's picture of this number.
/// Whose there are on the device, by the server: names, and whether they are to
/// be forgotten.
async fn stored(real: &Real, who: &common::Session) -> Vec<(String, bool)> {
    let uri = format!("/api/v1/remote/devices/{}/credentials", real.device);
    let (status, list) = real.bed.app.get_as(&uri, who).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let items = list["items"].as_array().unwrap().iter().map(|c| {
        (
            c["user"]["id"].as_str().unwrap().to_owned(),
            c["forgetting"].as_bool().unwrap(),
        )
    });
    items.collect()
}

async fn none_are_stored(real: &Real) {
    let folder = real.dir.path().join("credentials");
    let since = Instant::now();
    loop {
        let files = fs::read_dir(&folder).map_or(0, |f| f.count());
        let known = stored(real, &real.bed.admin).await;
        if files == 0 && known.is_empty() {
            return;
        }
        assert!(since.elapsed() < LIMIT, "{files} are there, {known:?}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn credentials_are_forgotten_from_the_web_ui(pool: PgPool) {
    let real = Real::new(pool).await;
    let (app, admin) = (&real.bed.app, &real.bed.admin);
    let acme = [real.bed.company.id.as_str()];
    let sam = real
        .bed
        .limited("sam@example.com", model::Role::ReadOnly, &acme)
        .await;
    let globex = common::bed::company(app, admin, "Globex").await;
    let ben = [globex.id.as_str()];
    let ben = real
        .bed
        .limited("ben@example.com", model::Role::Technician, &ben)
        .await;
    let of: uuid::Uuid = sqlx::query_scalar(
        "select id from users where email not in ('sam@example.com', 'ben@example.com')",
    )
    .fetch_one(&app.pool)
    .await
    .unwrap();
    let of = of.to_string();
    let all = format!("/api/v1/remote/devices/{}/credentials", real.device);
    let uri = format!("{all}/{of}");
    let forget = async |who| app.send(Method::DELETE, &uri, None, who).await.status;
    assert_eq!(forget(admin).await, StatusCode::NOT_FOUND, "none are there");
    let store = async || {
        let viewer = Viewer::new(real.start(&real.bed.server).await).await;
        viewer.credentials().await;
        viewer.says(StoreCredentials {
            user: "admin".into(),
            password: "secret".into(),
            domain: String::new(),
        });
        assert_eq!(viewer.credentials().await, (true, String::new()));
        viewer.ends().await;
        real.reason().await;
        assert_eq!(stored(&real, admin).await, [(of.clone(), false)]);
    };
    store().await;

    // Who may only look sees them; who may not even that does not.
    assert_eq!(stored(&real, &sam).await.len(), 1);
    assert_eq!(forget(&sam).await, StatusCode::FORBIDDEN);
    assert_eq!(app.get_as(&all, &ben).await.0, StatusCode::NOT_FOUND);
    assert_eq!(forget(&ben).await, StatusCode::NOT_FOUND);

    assert_eq!(forget(admin).await, StatusCode::NO_CONTENT);
    none_are_stored(&real).await;

    // A device that is offline does it when it is back.
    store().await;
    real.goes_down().await;
    assert_eq!(forget(admin).await, StatusCode::NO_CONTENT);
    assert_eq!(stored(&real, admin).await, [(of.clone(), true)]);
    real.comes_up().await;
    none_are_stored(&real).await;
    let forgets = real.bed.actions().await;
    let forgets = forgets.iter().filter(|a| *a == "remote.credentials_forget");
    assert_eq!(forgets.count(), 2);

    // What the device lost otherwise, the server learns when it starts.
    store().await;
    real.goes_down().await;
    fs::remove_dir_all(real.dir.path().join("credentials")).unwrap();
    real.comes_up().await;
    none_are_stored(&real).await;
}

fn pattern(width: u32, height: u32, number: u32) -> Arc<Bitmap> {
    let mut pattern = Pattern::new(width, height);
    loop {
        let Change { picture, .. } = pattern.next(Duration::from_secs(1)).unwrap();
        let bitmap = picture.unwrap().pixels.to_memory().unwrap();
        if capture::pattern::read(&bitmap) == Some(number) {
            return bitmap;
        }
    }
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_screenshot_is_the_picture_it_came_from(pool: PgPool) {
    let sizes = [(1280, 720), (400, 240)];
    let (real, _) = Real::with_displays(pool, &sizes).await;
    let mut options = real.start(&real.bed.server).await;
    // The second one is not looked at.
    options.start = StartStream {
        displays: vec![1],
        ..options.start
    };
    let viewer = Viewer::new(options).await;
    for (number, display) in [(1, 1), (2, 2), (3, 2), (4, 1)] {
        viewer.says(ScreenshotWanted { display, number });
        let shot = viewer.whole(Kind::Screenshot).await;
        assert_eq!(shot.number, number);
        let bitmap = Bitmap::from_png(&shot.data).unwrap();
        let (width, height) = sizes[display as usize - 1];
        let which = capture::pattern::read(&bitmap).unwrap();
        // The byte that means nothing is not sent.
        let mut whole = (*pattern(width, height, which)).clone();
        for pixel in whole.data.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
        assert!(bitmap == whole, "it is not picture {which}");
    }
    // One that is not there.
    viewer.says(ScreenshotWanted {
        display: 9,
        number: 5,
    });
    let said = viewer.hears("that it was not taken", |e| match e {
        Event::Notice(text) => Some(text.clone()),
        _ => None,
    });
    assert!(said.await.contains("was not taken"));
    viewer.ends().await;
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_copied_picture_is_on_both_sides(pool: PgPool) {
    let real = Real::new(pool).await;
    let line = Line::to(&real.bed.server).await;
    let options = real.start(&line.address).await;
    let viewer = Viewer::new(options).await;
    let theirs = real.clipboard.clone();
    let since = Instant::now();
    while !theirs.is_heard() {
        assert!(since.elapsed() < LIMIT);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let png = pattern(640, 480, 1).to_png().unwrap();
    theirs.copy_picture(&png);
    let heard = viewer.whole(Kind::ClipboardPicture).await;
    assert!(heard.data == png);
    let another = pattern(800, 600, 2).to_png().unwrap();
    let copy = Command::CopyPicture(another.clone());
    viewer.say.send(copy).unwrap();
    while theirs.picture() != another {
        assert!(since.elapsed() < LIMIT);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // A larger one is told, not sent.
    theirs.copy_picture(&vec![0; input::clipboard::MOST_PICTURE + 1]);
    let said = viewer.hears("that it is too large", |e| match e {
        Event::Notice(text) => Some(text.clone()),
        _ => None,
    });
    assert!(said.await.contains("larger than 20 MB"));
    assert!(!line.heard(&png[..64]));
    viewer.ends().await;
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn what_the_device_plays_is_heard_in_order_while_it_is_on(pool: PgPool) {
    let real = Real::new(pool).await;
    let line = Line::to(&real.bed.server).await;
    let viewer = Viewer::new(real.start(&line.address).await).await;
    real.sound.play(true);
    viewer.is(Switch::Sound, false).await;
    assert!(!real.sound.is_heard(), "nobody has asked for it");
    viewer.switches(Switch::Sound, true);
    viewer.is(Switch::Sound, true).await;
    let mut unpacker = sound::Unpacker::new().unwrap();
    let mut last: Option<SoundPart> = None;
    let mut loud = 0;
    for _ in 0..50 {
        let part = viewer.sound().await;
        if let Some(last) = &last {
            // Some may be left out where there is no time for them.
            assert!(part.number > last.number && part.captured_us > last.captured_us);
        }
        let samples = unpacker.unpack(&part.data).unwrap();
        loud += usize::from(samples.iter().any(|s| *s > 7000));
        last = Some(part);
    }
    assert!(loud > 45, "{loud}");
    assert!(!line.heard(&last.unwrap().data[..32]));
    // Silence is not sent, and said once it is over.
    real.sound.play(false);
    tokio::time::sleep(Duration::from_millis(300)).await;
    viewer.heard.lock().unwrap().clear();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let any = |heard: &Mutex<Vec<Event>>| {
        let heard = heard.lock().unwrap();
        heard.iter().any(|e| matches!(e, Event::Sound(_)))
    };
    assert!(!any(&viewer.heard));
    real.sound.play(true);
    assert!(viewer.sound().await.after_silence);
    // It goes on once the viewer is back, and ends with the session.
    line.cut();
    viewer.is(Switch::Sound, true).await;
    viewer.sound().await;
    viewer.ends().await;
    let since = Instant::now();
    while real.sound.is_heard() {
        assert!(since.elapsed() < LIMIT, "it is heard after the session");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// A moving picture in place of the technician's screen.
struct Moves;

impl client::share::Screen for Moves {
    fn open(&self) -> Result<Box<dyn Source>, capture::Error> {
        Ok(Box::new(Pattern::new(320, 180)))
    }

    fn encoder(
        &self,
        settings: video::Settings,
        _: Option<&capture::Device>,
        _: &[String],
    ) -> Result<Box<dyn video::Encoder>, video::Error> {
        Ok(Box::new(video::Plain::new(settings.width, settings.height)))
    }
}

/// A window that is not there any more.
struct Gone;

impl client::share::Screen for Gone {
    fn open(&self) -> Result<Box<dyn Source>, capture::Error> {
        Err(capture::Error::Failed("the window was closed".into()))
    }

    fn encoder(
        &self,
        _: video::Settings,
        _: Option<&capture::Device>,
        _: &[String],
    ) -> Result<Box<dyn video::Encoder>, video::Error> {
        Err(video::Error("there is nothing to encode".into()))
    }
}

/// Waits until the window at the device is so.
async fn board(real: &Real, what: &str, is: impl Fn(Option<&Seen>) -> bool) {
    let since = Instant::now();
    while !is(real.held.get().board.as_ref()) {
        assert!(since.elapsed() < LIMIT, "the window is not {what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn the_technicians_screen_is_shown_until_either_side_ends_it(pool: PgPool) {
    let real = Real::new(pool).await;
    let line = Line::to(&real.bed.server).await;
    let viewer = Viewer::new(real.start(&line.address).await).await;
    let share = |what: Option<Arc<dyn client::share::Screen>>| {
        let what = what.map(client::share::Shows);
        viewer.say.send(Command::Share(what)).unwrap();
    };
    let ended = |e: &Event| match e {
        Event::ShareEnded(reason) => Some(reason.clone()),
        _ => None,
    };
    share(Some(Arc::new(Moves)));
    let many = |n| move |b: Option<&Seen>| b.is_some_and(|b| b.pictures > n);
    board(&real, "showing", many(5)).await;
    {
        let held = real.held.get();
        let seen = held.board.as_ref().unwrap();
        assert!(seen.title.ends_with(" is sharing their screen"));
        assert!(!seen.title.starts_with("The technician"), "{}", seen.title);
        let last = seen.last.as_ref().unwrap();
        assert_eq!((last.width, last.height), (320, 180));
        assert!(capture::pattern::read(last).is_some());
    }
    // The same window goes on once the viewer is back.
    line.cut();
    viewer
        .hears("back", |e| {
            matches!(e, Event::State(State::Joined)).then_some(())
        })
        .await;
    let so_far = real.held.get().board.as_ref().unwrap().pictures;
    assert!(so_far > 5);
    board(&real, "going on", many(so_far + 5)).await;
    share(None);
    board(&real, "closed", |b| b.is_none()).await;
    // Whoever is at the device closes it, and it does not come back.
    share(Some(Arc::new(Moves)));
    board(&real, "showing again", many(2)).await;
    let close = real.held.get().board.as_mut().unwrap().close.take();
    close.unwrap()();
    assert_eq!(viewer.hears("the end", ended).await, "");
    line.cut();
    viewer
        .hears("back", |e| {
            matches!(e, Event::State(State::Joined)).then_some(())
        })
        .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(real.held.get().board.is_none());
    // What cannot be captured is said.
    share(Some(Arc::new(Gone)));
    let why = viewer.hears("the reason", ended).await;
    assert_eq!(why, "the window was closed");
    assert!(real.held.get().board.is_none());
    // And with the session it is gone.
    share(Some(Arc::new(Moves)));
    board(&real, "showing", many(2)).await;
    viewer.ends().await;
    board(&real, "gone", |b| b.is_none()).await;
}

/// How printing is, as the device says next: on, why it cannot be, and why it
/// went off.
async fn printing(viewer: &Viewer, on: bool) -> (String, String) {
    viewer
        .hears("how printing is", |e| match e {
            Event::Switches(all) => all
                .iter()
                .find(|s| s.switch() == Switch::Printing && s.on == on)
                .map(|s| (s.unavailable.clone(), s.ended.clone())),
            _ => None,
        })
        .await
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn what_is_printed_there_arrives_here(pool: PgPool) {
    let real = Real::new(pool).await;
    let line = Line::to(&real.bed.server).await;
    let device = &real.stage;
    let page = |name: &str, size: usize| Printed {
        name: name.into(),
        pages: 3,
        pdf: (0..size).map(|i| (i % 251) as u8).collect(),
    };
    let print = |printed: &Printed| device.paper().printed.push_back(printed.clone());
    let viewer = Viewer::new(real.start(&line.address).await).await;
    viewer.switches(Switch::Printing, true);
    assert_eq!(printing(&viewer, true).await, Default::default());
    assert!(device.paper().is_there);
    // Two at once come one after the other.
    let (letter, book) = (page("A letter", 900), page("A book", 5 << 20));
    print(&letter);
    print(&book);
    let mut numbers = Vec::new();
    for sent in [&letter, &book] {
        let blob = viewer.whole(Kind::Printed).await;
        assert_eq!((blob.name.as_str(), blob.pages), (sent.name.as_str(), 3));
        assert!(blob.data == sent.pdf);
        numbers.push(blob.number);
    }
    assert_ne!(numbers[0], numbers[1]);

    // One that a lost connection cut off comes again, and the printer stayed.
    print(&page("Another book", 60 << 20));
    let since = Instant::now();
    while !device.paper().printed.is_empty() {
        assert!(since.elapsed() < LIMIT);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    line.cut();
    viewer
        .hears("back", |e| {
            matches!(e, Event::State(State::Joined)).then_some(())
        })
        .await;
    let mut blob = viewer.whole(Kind::Printed).await;
    // So does the one before, by its number, if the device had not yet heard
    // that it arrived. The viewer's window knows it by that.
    if blob.number == numbers[1] {
        blob = viewer.whole(Kind::Printed).await;
    }
    assert_eq!(
        (blob.name.as_str(), blob.data.len()),
        ("Another book", 60 << 20)
    );
    assert!(device.paper().is_there);
    // The record of it is written soon.
    let since = Instant::now();
    loop {
        let session = real.session().await;
        let events = session["events"].as_array().unwrap();
        let of = |what: &str| events.iter().filter(|e| e["what"] == what).count();
        let on = events
            .iter()
            .any(|e| e["what"] == "printing" && e["on"] == true);
        if on && of("printed") == 3 {
            assert!(
                events
                    .iter()
                    .all(|e| e["what"] != "printed" || e["pages"] == 3)
            );
            break;
        }
        assert!(since.elapsed() < LIMIT, "{events:?}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // Another helper changes nothing about it.
    device.kill_helper();
    printing(&viewer, true).await;
    assert!(device.paper().is_there);

    // Somebody at the device removes it.
    device.paper().is_there = false;
    let (_, why) = printing(&viewer, false).await;
    assert!(why.contains("gone"), "{why}");
    viewer.switches(Switch::Printing, true);
    printing(&viewer, true).await;
    viewer.switches(Switch::Printing, false);
    printing(&viewer, false).await;
    assert!(!device.paper().is_there);

    // It ends with the session.
    viewer.switches(Switch::Printing, true);
    printing(&viewer, true).await;
    viewer.ends().await;
    let since = Instant::now();
    while device.paper().is_there {
        assert!(since.elapsed() < LIMIT, "the printer is still there");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    // Where there can be none, it says so.
    device.paper().cannot = Some("Not on this one.".into());
    let viewer = Viewer::new(real.start(&line.address).await).await;
    let said = viewer.hears("why not", |e| match e {
        Event::Switches(all) => all
            .iter()
            .find(|s| s.switch() == Switch::Printing && s.unavailable == "Not on this one.")
            .map(|_| ()),
        _ => None,
    });
    said.await;
    viewer.ends().await;
}

/// Until nothing of a session is left on the device.
async fn nothing_is_left(real: &Real, how: &str) {
    let since = Instant::now();
    loop {
        let left = [
            real.sound.is_heard(),
            real.held.get().board.is_some(),
            real.stage.paper().is_there,
        ];
        if left == [false; 3] {
            return;
        }
        assert!(since.elapsed() < LIMIT, "{how}: {left:?}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn nothing_outlives_its_session_however_it_ends(pool: PgPool) {
    let real = Real::new(pool).await;
    real.sound.play(true);
    let all_on = async || {
        let viewer = Viewer::new(real.start(&real.bed.server).await).await;
        for switch in [Switch::Sound, Switch::Printing] {
            viewer.switches(switch, true);
            viewer.is(switch, true).await;
        }
        let shows = Some(client::share::Shows(Arc::new(Moves)));
        viewer.say.send(Command::Share(shows)).unwrap();
        board(&real, "showing", |b| b.is_some_and(|b| b.pictures > 1)).await;
        viewer.sound().await;
        assert!(real.stage.paper().is_there);
        viewer
    };
    // With a new helper, all of it goes on.
    let viewer = all_on().await;
    real.stage.kill_helper();
    viewer.is(Switch::Sound, true).await;
    viewer.sound().await;
    board(&real, "going on", |b| b.is_some_and(|b| b.pictures > 1)).await;
    assert!(real.stage.paper().is_there);
    viewer.ends().await;
    nothing_is_left(&real, "the viewer said goodbye").await;
    real.reason().await;

    let viewer = all_on().await;
    viewer.runs.abort();
    nothing_is_left(&real, "the viewer was killed").await;
    real.reason().await;

    let viewer = all_on().await;
    let session = real.session().await;
    let uri = format!(
        "/api/v1/remote/sessions/{}",
        session["id"].as_str().unwrap()
    );
    let app = &real.bed.app;
    let res = app.send(Method::DELETE, &uri, None, &real.bed.admin).await;
    assert!(res.status.is_success(), "{}", res.status);
    nothing_is_left(&real, "it was ended in the browser").await;
    viewer.runs.await.unwrap();

    // The printer is Windows', and is removed when the agent is back.
    let viewer = all_on().await;
    real.goes_down().await;
    real.comes_up().await;
    nothing_is_left(&real, "the agent stopped").await;
    viewer.ends().await;
    real.reason().await;

    let _viewer = all_on().await;
    let off = |p: &mut Option<wire::Policy>| p.as_mut().unwrap().remote_access = false;
    real.policy.send_modify(off);
    nothing_is_left(&real, "remote access was switched off").await;
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn the_viewer_says_what_it_waits_for_at_the_device(pool: PgPool) {
    let real = Real::new(pool).await;
    let missing = |now: Option<(Missing, &str)>| {
        real.held.get().missing = now.map(|(what, why)| (what, why.to_owned()));
    };
    let because = |e: &Event| match e {
        Event::NoPicture(why, asked) => Some((why.clone(), *asked)),
        Event::Notice(text) => panic!("a notice as well: {text}"),
        _ => None,
    };
    let shown = |e: &Event| match e {
        Event::Displays(all) => Some(all.len()),
        _ => None,
    };
    missing(Some((Missing::Asked, "Somebody is asked")));
    let viewer = Viewer::new(real.start(&real.bed.server).await).await;
    let why = viewer.hears("what is missing", because).await;
    assert_eq!(why, ("Somebody is asked".into(), true));
    missing(None);
    assert!(viewer.hears("the displays", shown).await > 0);
    // It goes, and comes back.
    missing(Some((Missing::Now, "It is locked")));
    let why = viewer.hears("that it is gone", because).await;
    assert_eq!(why, ("It is locked".into(), false));
    missing(None);
    assert!(viewer.hears("the displays again", shown).await > 0);
    missing(Some((Missing::Over, "Somebody said no")));
    let report = viewer.runs.await.unwrap();
    assert_eq!(report.ended, "Somebody said no.");
}
