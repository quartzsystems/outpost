// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Files from one folder to another, over a line that is cut now and then.

#![allow(clippy::unwrap_used)]

use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant, SystemTime},
};

use files::{Give, Giver, Order, Progress, Take, Taker, Told, notes};
use session::bulk::{Behind, Item, Taken};
use wire::remote::{Existing, FileOutcome, GoOnFrom, file_outcome::Outcome};

const LIMIT: Duration = Duration::from_secs(20);
const ID: u64 = 0xab;

/// Both ends and the line between them.
struct Bed {
    dir: tempfile::TempDir,
    outcomes: Mutex<BTreeMap<u64, FileOutcome>>,
    /// What was said to be in the way.
    asked: Mutex<Vec<String>>,
}

/// What to do on the way.
#[derive(Default, Clone, Copy)]
struct Way {
    /// The line is cut after so many bytes, each time, so often.
    cut_after: Option<(u64, u32)>,
    /// With each cut the taker's process ends as well.
    restarts: bool,
    /// How to answer.
    existing: Option<(Existing, bool)>,
    /// A byte is changed on the way.
    spoil: bool,
}

impl Bed {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        for name in ["from", "to"] {
            fs::create_dir(dir.path().join(name)).unwrap();
        }
        Self {
            dir,
            outcomes: Mutex::default(),
            asked: Mutex::default(),
        }
    }

    fn path(&self, below: &str) -> std::path::PathBuf {
        self.dir.path().join(below)
    }

    fn write(&self, below: &str, bytes: &[u8]) {
        let path = self.path(below);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn taker(&self, told: &mpsc::Sender<Told>, again_from: Option<u64>) -> Taker {
        let told = Mutex::new(told.clone());
        let take = Take {
            transfer: ID,
            folder: self.path("to"),
            notes: self.path("notes"),
            session: "one".into(),
            again_from,
            progress: Arc::default(),
        };
        let tell = move |t| {
            let _ = told.lock().unwrap().send(t);
        };
        Taker::start(take, Arc::new(tell)).unwrap()
    }

    /// Sends these from the one folder to the other.
    fn carry(&self, sources: &[&str], way: Way) -> Option<String> {
        let (wake, woken) = mpsc::channel();
        let wake = Mutex::new(wake);
        let behind = Arc::new(Behind::new(move || {
            let _ = wake.lock().unwrap().send(());
        }));
        let taken = Arc::new(Taken::new(|| {}));
        let (say, told) = mpsc::channel();
        let give = |from: Option<GoOnFrom>| {
            let say = Mutex::new(say.clone());
            let give = Give {
                transfer: ID,
                sources: sources.iter().map(|s| self.path("from").join(s)).collect(),
                from,
                progress: Arc::new(Progress::default()),
            };
            let tell = move |t| {
                let _ = say.lock().unwrap().send(t);
            };
            Giver::start(give, behind.clone(), Arc::new(tell))
        };
        let mut taker = Some(self.taker(&say, None));
        behind.joined();
        taken.joined();
        behind.counted();
        let mut giver = Some(give(None));
        let (mut cuts, mut passed) = (0, 0);
        let began = Instant::now();
        loop {
            assert!(began.elapsed() < LIMIT, "it does not end");
            if let Some(news) = taken.news() {
                let now = i64::try_from(began.elapsed().as_micros()).unwrap();
                behind.seen(news.bytes, now);
            }
            for told in told.try_iter() {
                match told {
                    Told::Outcome(o) | Told::OutcomeAgain(o) => {
                        if let Some(giver) = &giver {
                            giver.outcome(o.index);
                        }
                        self.outcomes.lock().unwrap().insert(o.index, o);
                    }
                    Told::GoOnFrom(from) => giver = Some(give(Some(from))),
                    Told::Exists(e) => {
                        self.asked.lock().unwrap().push(e.path);
                        if let Some((existing, all)) = way.existing {
                            taker
                                .as_ref()
                                .unwrap()
                                .tell(Order::Decide(e.index, existing, all));
                        }
                    }
                    Told::Ended(why) => return why,
                }
            }
            let Some(item) = behind.next(i64::try_from(began.elapsed().as_micros()).unwrap())
            else {
                let _ = woken.recv_timeout(Duration::from_millis(1));
                continue;
            };
            let mut item = item;
            let receipt = taken.receipt(item.clone().from_device().bulk_bytes());
            if let Item::Piece(p) = &mut item {
                passed += p.data.len() as u64;
                if way.spoil {
                    let mut bytes = p.data.to_vec();
                    bytes[0] ^= 1;
                    p.data = bytes.into();
                }
            }
            let order = Order::Item(item, receipt);
            taker.as_ref().unwrap().tell(order);
            if let Some((after, times)) = way.cut_after
                && passed > after
                && cuts < times
            {
                (cuts, passed) = (cuts + 1, 0);
                giver = None;
                behind.apart();
                if way.restarts {
                    // A process that is ended does not tidy up: what it had is
                    // put back as it was.
                    let (parts, note) = self.parts_and_note();
                    drop(taker.take());
                    for (path, bytes) in parts.into_iter().chain([note]) {
                        fs::create_dir_all(path.parent().unwrap()).unwrap();
                        fs::write(path, bytes).unwrap();
                    }
                    for _ in told.try_iter() {}
                    let known = self.outcomes.lock().unwrap();
                    let unknown = (0..).find(|i| !known.contains_key(i)).unwrap();
                    drop(known);
                    taker = Some(self.taker(&say, Some(unknown)));
                }
                behind.joined();
                taken.joined();
                behind.counted();
                taker.as_ref().unwrap().tell(Order::Again);
            }
        }
    }

    #[allow(clippy::type_complexity)]
    fn parts_and_note(
        &self,
    ) -> (
        Vec<(std::path::PathBuf, Vec<u8>)>,
        (std::path::PathBuf, Vec<u8>),
    ) {
        // Whatever is written is written after a moment.
        std::thread::sleep(Duration::from_millis(100));
        let all = tree(&self.path("to"));
        let parts = all.keys().filter(|p| p.ends_with(".part"));
        let parts = parts.map(|p| (self.path("to").join(p), all[p].clone().unwrap()));
        let note = self.path("notes").join(format!("{ID:016x}"));
        // Windows lets nobody read what somebody has locked; its own handle may.
        let mut text = "one\n".to_owned();
        for p in all.keys().filter(|p| p.ends_with(".part")) {
            let folder = self.path("to").canonicalize().unwrap().join(p);
            let index: u64 = p
                .rsplit('-')
                .next()
                .unwrap()
                .trim_end_matches(".part")
                .parse()
                .unwrap();
            text += &format!("{}\n", folder.parent().unwrap().display());
            let source = self.path("from").join("large.bin");
            if let Ok(about) = fs::metadata(&source) {
                let ns = about
                    .modified()
                    .unwrap()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .unwrap();
                text += &format!(">{index} {} {} large.bin\n", about.len(), ns.as_nanos());
            }
        }
        (parts.collect(), (note, text.into_bytes()))
    }

    fn outcome(&self, index: u64) -> FileOutcome {
        self.outcomes.lock().unwrap()[&index].clone()
    }
}

/// Everything below a folder: what is in each file, and `None` for a folder.
fn tree(root: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
    let mut all = BTreeMap::new();
    let mut left = vec![root.to_owned()];
    while let Some(folder) = left.pop() {
        for entry in fs::read_dir(&folder).unwrap().flatten() {
            let path = entry.path();
            let name = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if path.is_dir() {
                all.insert(name, None);
                left.push(path);
            } else {
                all.insert(name, Some(fs::read(&path).unwrap()));
            }
        }
    }
    all
}

fn noise(size: usize) -> Vec<u8> {
    let mut x = 0x9e37_79b9_7f4a_7c15u64;
    (0..size)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x.to_le_bytes()[0]
        })
        .collect()
}

fn some_files(bed: &Bed) {
    bed.write("from/a/one.txt", b"one");
    bed.write("from/a/empty", b"");
    bed.write("from/a/b/ünï cödé €.txt", b"two");
    bed.write("from/a/b/large.bin", &noise(3_000_000));
    fs::create_dir(bed.path("from/a/nothing in it")).unwrap();
    for i in 0..300 {
        bed.write(
            &format!("from/a/many/{i}.dat"),
            format!("file {i}").as_bytes(),
        );
    }
}

#[test]
fn a_folder_arrives_as_it_is() {
    let bed = Bed::new();
    some_files(&bed);
    let long_ago = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    let file = fs::OpenOptions::new()
        .write(true)
        .open(bed.path("from/a/one.txt"))
        .unwrap();
    file.set_modified(long_ago).unwrap();
    drop(file);
    assert_eq!(bed.carry(&["a"], Way::default()), None);
    assert_eq!(tree(&bed.path("to")), tree(&bed.path("from")));
    let arrived = fs::metadata(bed.path("to/a/one.txt")).unwrap();
    assert_eq!(arrived.modified().unwrap(), long_ago);
    let time = |p: &str| fs::metadata(bed.path(p)).unwrap().modified().unwrap();
    assert_eq!(time("to/a/many"), time("from/a/many"));
    // Everything has its outcome, and nothing is noted any more.
    assert_eq!(
        bed.outcomes.lock().unwrap().len(),
        tree(&bed.path("from")).len()
    );
    assert!(!notes::any(&bed.path("notes")));
}

#[test]
fn what_is_cut_off_goes_on_from_where_it_was() {
    for restarts in [false, true] {
        let bed = Bed::new();
        some_files(&bed);
        bed.write("from/large.bin", &noise(12_000_000));
        let way = Way {
            cut_after: Some((2_000_000, 4)),
            restarts,
            ..Way::default()
        };
        assert_eq!(bed.carry(&["large.bin", "a"], way), None);
        assert_eq!(
            tree(&bed.path("to")),
            tree(&bed.path("from")),
            "restarts: {restarts}"
        );
        // Nobody was asked about what the transfer itself had put there.
        assert!(bed.asked.lock().unwrap().is_empty());
    }
}

#[test]
fn nothing_is_replaced_unasked() {
    let expected = [
        (
            Existing::Replace,
            vec![("f.txt", "new"), ("g.txt", "new g")],
        ),
        (Existing::Skip, vec![("f.txt", "old"), ("g.txt", "old g")]),
        (
            Existing::KeepBoth,
            vec![
                ("f (2).txt", "new"),
                ("f.txt", "old"),
                ("g (2).txt", "new g"),
                ("g.txt", "old g"),
            ],
        ),
    ];
    for (existing, expected) in expected {
        for all in [false, true] {
            let bed = Bed::new();
            for (name, text) in [("f", "new"), ("g", "new g")] {
                bed.write(&format!("from/{name}.txt"), text.as_bytes());
                bed.write(
                    &format!("to/{name}.txt"),
                    text.replace("new", "old").as_bytes(),
                );
            }
            let way = Way {
                existing: Some((existing, all)),
                ..Way::default()
            };
            assert_eq!(bed.carry(&["f.txt", "g.txt"], way), None);
            let there = tree(&bed.path("to"));
            let there: Vec<_> = there
                .iter()
                .map(|(n, b)| {
                    (
                        n.as_str(),
                        std::str::from_utf8(b.as_deref().unwrap()).unwrap(),
                    )
                })
                .collect();
            assert_eq!(there, expected, "{existing:?} all: {all}");
            let outcome = bed.outcome(0).outcome();
            assert_eq!(outcome == Outcome::Skipped, existing == Existing::Skip);
        }
    }
}

#[test]
fn a_large_file_that_is_skipped_is_not_sent_to_its_end() {
    let bed = Bed::new();
    bed.write("from/large.bin", &noise(60_000_000));
    bed.write("to/large.bin", b"old");
    let way = Way {
        existing: Some((Existing::Skip, false)),
        ..Way::default()
    };
    assert_eq!(bed.carry(&["large.bin"], way), None);
    assert_eq!(
        tree(&bed.path("to"))["large.bin"].as_deref(),
        Some(&b"old"[..])
    );
}

#[test]
fn one_that_is_read_only_is_replaced_if_somebody_says_so() {
    let bed = Bed::new();
    bed.write("from/f", b"new");
    bed.write("to/f", b"old");
    let mut may = fs::metadata(bed.path("to/f")).unwrap().permissions();
    may.set_readonly(true);
    fs::set_permissions(bed.path("to/f"), may).unwrap();
    let way = Way {
        existing: Some((Existing::Replace, false)),
        ..Way::default()
    };
    assert_eq!(bed.carry(&["f"], way), None);
    assert_eq!(fs::read(bed.path("to/f")).unwrap(), b"new");
}

#[test]
fn what_is_changed_on_the_way_is_not_kept() {
    let bed = Bed::new();
    bed.write("from/f", b"right");
    let way = Way {
        spoil: true,
        ..Way::default()
    };
    assert_eq!(bed.carry(&["f"], way), None);
    let outcome = bed.outcome(0);
    assert_eq!(outcome.outcome(), Outcome::Failed);
    assert_eq!(outcome.trouble, "what arrived is not what was sent");
    assert!(tree(&bed.path("to")).is_empty());
}

#[test]
fn what_is_not_there_does_not_hold_up_the_others() {
    let bed = Bed::new();
    bed.write("from/f", b"there");
    bed.write("to/folder", b"a file where a folder is to be");
    fs::create_dir(bed.path("from/folder")).unwrap();
    bed.write("from/folder/inside", b"x");
    assert_eq!(bed.carry(&["missing", "folder", "f"], Way::default()), None);
    let outcomes: Vec<_> = (0..4).map(|i| bed.outcome(i)).collect();
    let how: Vec<_> = outcomes.iter().map(FileOutcome::outcome).collect();
    use Outcome::{Failed, Stored};
    assert_eq!(how, [Failed, Failed, Failed, Stored]);
    assert_eq!(outcomes[0].trouble, "it is not there any more");
    assert_eq!(outcomes[1].trouble, "there is a file of that name");
    assert_eq!(fs::read(bed.path("to/f")).unwrap(), b"there");
}

#[test]
fn one_that_is_given_up_leaves_nothing() {
    use wire::remote::{FileBegin, FilePiece};
    let bed = Bed::new();
    let (say, _told) = mpsc::channel();
    let begin = |taker: &Taker| {
        let taken = Arc::new(Taken::new(|| {}));
        let first = FileBegin {
            transfer: ID,
            path: "f".into(),
            size: 100,
            ..FileBegin::default()
        };
        let half = FilePiece {
            transfer: ID,
            data: vec![1; 50].into(),
            ..FilePiece::default()
        };
        for item in [Item::Begin(first), Item::Piece(half)] {
            taker.tell(Order::Item(item, taken.receipt(0)));
        }
    };
    let taker = bed.taker(&say, None);
    begin(&taker);
    while tree(&bed.path("to")).is_empty() {
        std::thread::yield_now();
    }
    // Whoever tidies up leaves alone what is being worked at.
    notes::sweep(&bed.path("notes"), None);
    assert_eq!(tree(&bed.path("to")).len(), 1);
    drop(taker);
    assert!(tree(&bed.path("to")).is_empty());
    assert!(!notes::any(&bed.path("notes")));

    // One whose process was ended.
    let folder = bed.path("to").canonicalize().unwrap();
    let part = notes::part(ID, 0);
    bed.write(&format!("to/{part}"), b"half");
    bed.write("to/kept", b"kept");
    bed.write(
        &format!("notes/{ID:016x}"),
        format!("one\n{}\n", folder.display()).as_bytes(),
    );
    notes::sweep(&bed.path("notes"), Some("one"));
    assert!(bed.path("to").join(&part).exists(), "its session may go on");
    notes::sweep(&bed.path("notes"), None);
    assert_eq!(
        tree(&bed.path("to")).into_keys().collect::<Vec<_>>(),
        ["kept"]
    );
    assert!(!notes::any(&bed.path("notes")));
}

/// Neither long paths nor names that Windows takes for something else are in
/// the way.
#[test]
fn odd_names_arrive() {
    let bed = Bed::new();
    let from = bed.path("from").canonicalize().unwrap();
    let mut deep = from.join("deep");
    for _ in 0..12 {
        deep.push("a folder with quite a long name");
    }
    fs::create_dir_all(&deep).unwrap();
    fs::write(deep.join("file"), b"x").unwrap();
    for name in [
        "ends with a dot.",
        "ends with a space ",
        "NUL.txt",
        " .hidden",
    ] {
        fs::write(from.join("deep").join(name), name).unwrap();
    }
    assert_eq!(bed.carry(&["deep"], Way::default()), None);
    let whole = |p: &str| tree(&bed.path(p).canonicalize().unwrap());
    assert_eq!(whole("to"), whole("from"));
}
