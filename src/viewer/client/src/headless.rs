// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A viewer without a window, for tests and measurements. It looks at every
//! picture of the test pattern, and says whether each is the one it should be.

use std::{
    collections::BTreeMap, fmt, path::PathBuf, sync::mpsc as blocking, thread, time::Duration,
};

use capture::{Pixels, pattern};
use session::timing::{now_us, percentile};
use tokio::{sync::mpsc, time::sleep};
use wire::remote::{Codec, DropAsked, StreamStarted, Usage, drop_target::Kind};

use crate::{
    connection::{Command, Event, Options, State, run},
    stats::{STAGES, Shown, Summary},
    transfers::{Files, Going},
};

/// What was seen of one display.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    pub width: u32,
    pub height: u32,
    /// How often its stream began.
    pub streams: u32,
    pub pictures: u64,
    pub wrong: u64,
}

/// What came of a session.
#[derive(Default)]
pub struct Report {
    pub pictures: u64,
    /// The pictures' numbers were read, so that the next three say something.
    pub checked: bool,
    /// Pictures whose number could not be read, or went backwards.
    pub wrong: u64,
    /// Pictures of the pattern that were never sent, as counted here and as
    /// the device says.
    pub skipped: u64,
    pub dropped: u64,
    /// Frames that were sent and did not arrive.
    pub lost: u64,
    pub bytes: u64,
    /// Between the first picture and the last, in microseconds.
    pub lasted_us: i64,
    /// From the start to the first picture.
    pub first_us: i64,
    /// The latest one that began.
    pub stream: Option<StreamStarted>,
    pub displays: BTreeMap<u32, Seen>,
    pub decoder: String,
    pub summary: Summary,
    /// Every picture, if they are wanted.
    pub shown: Vec<Shown>,
    pub usage: Vec<Usage>,
    /// How much the viewer itself used.
    pub viewer: Vec<Usage>,
    /// How long input took until the device had acted on it, in microseconds.
    pub input: Vec<i64>,
    /// What became of the keys that were typed, for people.
    pub keys: Option<String>,
    /// How late sound was heard, now and then, in microseconds.
    pub sound: Vec<i64>,
    pub round_trip_us: i64,
    pub notices: Vec<String>,
    pub ended: String,
    /// The server has a newer viewer, which was to be there first: this is its
    /// version, and the ticket is still good.
    pub newer: Option<String>,
}

impl fmt::Display for Report {
    #[allow(clippy::cast_precision_loss)]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let seconds = self.lasted_us.max(1) as f64 / 1e6;
        if let Some(s) = &self.stream {
            writeln!(f, "Picture    {} x {}", s.width, s.height)?;
            writeln!(f, "Capture    {}", s.capture)?;
            let kind = if s.hardware { "hardware" } else { "software" };
            writeln!(f, "Encoder    {} ({kind})", s.encoder)?;
            writeln!(f, "Decoder    {}", self.decoder)?;
        }
        writeln!(
            f,
            "Pictures   {} in {seconds:.1} s, {:.1} a second, {:.2} Mbit/s",
            self.pictures,
            self.pictures as f64 / seconds,
            self.bytes as f64 * 8.0 / seconds / 1e6,
        )?;
        if self.checked {
            writeln!(
                f,
                "Checked    {} wrong, {} lost, {} skipped at the source ({} by its own count)",
                self.wrong, self.lost, self.skipped, self.dropped,
            )?;
        } else {
            writeln!(f, "Given up   {} at the source", self.dropped)?;
        }
        writeln!(f, "First      {:.0} ms", self.first_us as f64 / 1e3)?;
        writeln!(f, "Round trip {:.2} ms", self.round_trip_us as f64 / 1e3)?;
        for (name, usage) in [("Device", &self.usage), ("Viewer", &self.viewer)] {
            if usage.is_empty() {
                continue;
            }
            let count = usage.len() as f32;
            let cpu = usage.iter().map(|u| u.cpu_percent).sum::<f32>() / count;
            let most = usage.iter().map(|u| u.memory_bytes).max().unwrap_or(0);
            writeln!(
                f,
                "{name}     {cpu:.1}% of a core, {} MB at most",
                most >> 20
            )?;
        }
        writeln!(f, "Stage      median ms   95% ms")?;
        for (name, took) in STAGES.iter().zip(self.summary.stages()) {
            if let Some((median, most)) = took {
                writeln!(
                    f,
                    "{name:<10} {:>9.2} {:>8.2}",
                    median as f64 / 1e3,
                    most as f64 / 1e3
                )?;
            }
        }
        for (name, all) in [("Input", &self.input), ("Sound", &self.sound)] {
            let mut all = all.clone();
            let (Some(median), Some(most)) =
                (percentile(&mut all, 0.5), percentile(&mut all, 0.95))
            else {
                continue;
            };
            writeln!(
                f,
                "{name:<10} {:>9.2} {:>8.2}",
                median as f64 / 1e3,
                most as f64 / 1e3
            )?;
        }
        if let Some(keys) = &self.keys {
            writeln!(f, "Keys       {keys}")?;
        }
        for notice in &self.notices {
            writeln!(f, "Notice     {notice}")?;
        }
        write!(f, "Ended      {}", self.ended)
    }
}

/// Takes part in a session until it ends, `pictures` have come or it has
/// lasted for `limit`.
pub async fn view(options: Options, pictures: u64, limit: Duration) -> Report {
    let (say, commands) = mpsc::unbounded_channel();
    view_with(options, pictures, limit, say, commands, |_| {}).await
}

/// The same, with somebody who says more and watches along.
pub async fn view_with(
    options: Options,
    pictures: u64,
    limit: Duration,
    say: mpsc::UnboundedSender<Command>,
    commands: mpsc::UnboundedReceiver<Command>,
    watch: impl Fn(&Event) + Sync,
) -> Report {
    let began = now_us();
    let (event, events) = blocking::channel();
    let enough = say.clone();
    let looker = thread::spawn(move || look(&events, pictures, &enough, began));
    {
        let session = run(options, commands, |e| {
            watch(&e);
            let _ = event.send(e);
        });
        tokio::pin!(session);
        tokio::select! {
            () = &mut session => {}
            () = sleep(limit) => {
                let _ = say.send(Command::End("the time was up".into()));
                session.await;
            }
        }
    }
    drop(event);
    tokio::task::spawn_blocking(move || looker.join().unwrap_or_default())
        .await
        .unwrap_or_default()
}

/// Drops a file onto the middle of the device's primary display, and sends it
/// where that says. What came of it, for people.
pub async fn drop_on_middle(options: Options, file: PathBuf, limit: Duration) -> String {
    let (say, commands) = mpsc::unbounded_channel();
    let (tell, mut told) = mpsc::unbounded_channel();
    let end = |why: &str| {
        let _ = say.send(Command::End(why.into()));
    };
    let mut came = "nothing: no answer has come".to_owned();
    let session = run(options, commands, |e| {
        let _ = tell.send(e);
    });
    tokio::pin!(session);
    let until = sleep(limit);
    tokio::pin!(until);
    let (mut middle, mut asked) = (None, false);
    loop {
        let event = tokio::select! {
            () = &mut session => return came,
            () = &mut until => {
                end("the time was up");
                session.await;
                return came;
            }
            Some(event) = told.recv() => event,
        };
        match event {
            Event::Displays(displays) => {
                let first = displays.iter().find(|d| d.primary).or(displays.first());
                middle = first.map(|d| (d.id, d.width / 2, d.height / 2));
            }
            Event::Picture(_) if !asked => {
                if let Some((display, x, y)) = middle {
                    asked = true;
                    let ask = DropAsked {
                        request: 1,
                        display,
                        x,
                        y,
                    };
                    let _ = say.send(Command::Say(ask.into()));
                }
            }
            Event::DropTarget(target) => {
                let kind = match target.kind() {
                    Kind::Nowhere => {
                        came = "nowhere".into();
                        end("there is no folder");
                        continue;
                    }
                    Kind::Desktop => "the desktop",
                    Kind::Folder => "a folder",
                };
                came = format!("{kind}: {}", target.folder);
                let send = Files::Send(vec![file.clone()], target.folder);
                let _ = say.send(Command::Files(send));
            }
            Event::Transfer(t) if t.state != Going::On => {
                came = format!("{came} ({:?})", t.state);
                end("it is over");
            }
            Event::State(State::Ended(reason)) => came = format!("{came}; {reason}"),
            _ => {}
        }
    }
}

fn look(
    events: &blocking::Receiver<Event>,
    pictures: u64,
    enough: &mpsc::UnboundedSender<Command>,
    began: i64,
) -> Report {
    let mut report = Report {
        checked: true,
        ..Report::default()
    };
    // Each display's decoder, and the number of its last picture.
    let mut decoders = BTreeMap::new();
    let mut widths = BTreeMap::new();
    let mut last_frame = 0;
    let mut first_shown = 0;
    while let Ok(event) = events.recv() {
        match event {
            Event::Displays(displays) => {
                widths = displays.iter().map(|d| (d.id, d.width)).collect();
            }
            Event::Stream(stream) => {
                let codec = match stream.codec() {
                    Codec::H264 => video::Codec::H264,
                    Codec::Tiles => video::Codec::Tiles,
                    _ => video::Codec::Plain,
                };
                match video::decoder(codec, stream.width, stream.height, None, false) {
                    Ok(d) => {
                        report.decoder = d.name();
                        decoders.insert(stream.display, (d, 0));
                    }
                    Err(e) => report.notices.push(e.to_string()),
                }
                let seen = report.displays.entry(stream.display).or_default();
                (seen.width, seen.height) = (stream.width, stream.height);
                seen.streams += 1;
                report.stream = Some(stream);
            }
            // More may be on their way when there were enough.
            Event::Picture(_) if report.pictures == pictures => {}
            Event::Picture(arrived) => {
                let display = arrived.frame.display;
                let Some((d, last_number)) = decoders.get_mut(&display) else {
                    continue;
                };
                let seen = report.displays.entry(display).or_default();
                if last_frame != 0 {
                    report.lost += arrived.frame.number.saturating_sub(last_frame + 1);
                }
                last_frame = arrived.frame.number;
                let pixels = match d.decode(&arrived.frame.data) {
                    Ok(Some(pixels)) => pixels,
                    Ok(None) => continue,
                    Err(e) => {
                        report.notices.push(e.to_string());
                        report.wrong += 1;
                        seen.wrong += 1;
                        continue;
                    }
                };
                let decoded = now_us();
                let shown = Shown::new(&arrived, decoded, decoded);
                if first_shown == 0 {
                    first_shown = decoded;
                    report.first_us = decoded - began;
                }
                report.lasted_us = decoded - first_shown;
                report.pictures += 1;
                seen.pictures += 1;
                report.bytes += shown.bytes as u64;
                report.dropped = shown.dropped;
                match number(&pixels, widths.get(&display).copied()) {
                    // The last one again, to be sharper.
                    Some(n) if n == *last_number => {}
                    Some(n) if n > *last_number => {
                        // Every stream's pattern begins with 1.
                        report.skipped += u64::from(n - *last_number - 1);
                        *last_number = n;
                    }
                    _ => {
                        report.wrong += 1;
                        seen.wrong += 1;
                    }
                }
                report.summary.add(&shown);
                report.shown.push(shown);
                if report.pictures == pictures {
                    let _ = enough.send(Command::End("it has seen enough".into()));
                }
            }
            Event::Usage(usage) => report.usage.push(usage),
            Event::RoundTrip(round) => report.round_trip_us = round,
            Event::Notice(notice) | Event::NoPicture(notice, _) => report.notices.push(notice),
            Event::State(State::Ended(reason)) => report.ended = reason,
            Event::State(State::UpdateOffered(version)) => {
                report.newer = Some(version);
                let _ = enough.send(Command::End("a newer viewer is needed".into()));
            }
            _ => {}
        }
    }
    report
}

/// The number of the pattern on a display this wide, whose picture may be
/// smaller.
fn number(pixels: &Pixels, width: Option<u32>) -> Option<u32> {
    let bitmap = pixels.to_memory().ok()?;
    let smaller = width.map_or(1, |w| w / bitmap.width.max(1));
    pattern::read_smaller(&bitmap, smaller.max(1))
}
