// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A session's connection, from the ticket to the reason it ended.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use link::remote::{Receiver, Sender, connect_viewer};
use session::{
    blob::{Blob, Blobs},
    bulk::Item,
    channel::{Agreed, Half, Opener, Sealer, Side},
    frames::{Assembler, Frame},
    line::Line,
    text::Texts,
    timing::{Clock, now_us},
};
use signing::{PublicKey, SessionKey, manifest::System};
use tokio::{
    sync::mpsc,
    time::{Instant, sleep, sleep_until, timeout},
};
use wire::{
    HANDSHAKE_LIMIT, HEARTBEAT_EVERY, Message,
    remote::{
        AWAY_LIMIT, Abilities, CredentialsState, CursorMoved, CursorShape, DeviceKey,
        DeviceMessage, Display, DropTarget, Ended, FileExists, FileOutcome, Folder,
        Frame as WireFrame, FrameSeen, FrameTimes, Happened, LogonSessions, Ping, Preview,
        PrintedArrived, RESTART_LIMIT, Relay, RestartWanted, Resume, SoundPart, StartStream,
        StreamStarted, SwitchState, TICKET_GOOD_FOR, TimeAsked, Usage, ViewerHello, ViewerMessage,
        ViewerWelcome, blob_part::Kind, device_message, relay, viewer_hello::Who, viewer_message,
    },
};

use zeroize::Zeroize;

use crate::{
    share,
    transfers::{self, Files, Transfer},
};

const TRY_EVERY: Duration = Duration::from_secs(1);
const GOODBYE: Duration = Duration::from_secs(2);
/// How often the device's clock is asked for: at first quickly, since nothing
/// can be said about any delay before.
const ASK_AT_FIRST: Duration = Duration::from_millis(60);
const ASK_EVERY: Duration = Duration::from_secs(1);

#[derive(Debug, Clone)]
pub struct Options {
    pub server_url: String,
    pub ticket: String,
    pub version: String,
    /// What to show at first; see [`Command::Show`].
    pub start: StartStream,
    /// The directory for what has to be remembered beyond this process.
    pub state: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Connecting,
    /// The server has this newer viewer. It waits for [`Command::NotNow`] or
    /// the end.
    UpdateOffered(String),
    /// For the device to answer, or to come back.
    WaitingForDevice,
    Joined,
    /// It restarts, and is waited for.
    Restarting,
    /// Our own connection was lost; how often it was tried again.
    Reconnecting(u32),
    Ended(String),
}

/// A picture that has arrived.
#[derive(Debug, Clone)]
pub struct Arrived {
    pub frame: Frame,
    pub received_us: i64,
    /// The device's times by this machine's clock.
    pub times: Option<FrameTimes>,
}

/// Which device it is, as Outpost knows it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    /// The one it was given in Outpost.
    pub name: String,
    pub host_name: String,
    pub company: String,
    pub site: String,
    pub operating_system: String,
    /// The address of its page in the web UI, if the server has said one.
    pub page: Option<String>,
}

impl Device {
    fn of(welcome: &ViewerWelcome, server_url: &str) -> Self {
        let is_path = welcome.page.starts_with('/')
            && !welcome.page.starts_with("//")
            && welcome
                .page
                .bytes()
                .all(|b| b.is_ascii_graphic() && b != b'"');
        let server = server_url.trim_end_matches('/');
        Self {
            id: welcome.device_id.clone(),
            name: welcome.device_name.clone(),
            host_name: welcome.host_name.clone(),
            company: welcome.company.clone(),
            site: welcome.site.clone(),
            operating_system: welcome.operating_system.clone(),
            page: is_path.then(|| format!("{server}{}", welcome.page)),
        }
    }
}

#[derive(Debug, Clone)]
pub enum Event {
    State(State),
    Device(Device),
    /// Whether whoever sits here may restart it.
    MayRestart(bool),
    Displays(Vec<Display>),
    Stream(StreamStarted),
    Picture(Arrived),
    CursorShape(CursorShape),
    CursorMoved(CursorMoved),
    /// The device has acted on this input: its number, and when by this
    /// machine's clock, once that can be said; and whether its system did not
    /// take it.
    InputDone(u64, Option<i64>, bool),
    Notice(String),
    /// Nothing is shown now, until [`Event::Displays`]: the reason, for people,
    /// and whether somebody at the device is being asked.
    NoPicture(String, bool),
    Usage(Usage),
    /// A small picture of a display that is not shown.
    Preview(Preview),
    LogonSessions(LogonSessions),
    /// How all of the device's switches are.
    Switches(Vec<SwitchState>),
    /// This was copied at the device.
    Copied(String),
    /// This has arrived whole: a copied picture, a screenshot or printed pages.
    Blob(Blob),
    /// 20 ms of what the device plays, with when by this machine's clock.
    Sound(SoundPart),
    /// In microseconds, the quickest of late.
    RoundTrip(i64),
    /// What the device can do beyond showing its screen; not said by an older
    /// agent.
    Abilities(Abilities),
    /// A part of what is in a folder on the device.
    Folder(Folder),
    Transfer(Transfer),
    /// Where files go that were dropped onto the picture.
    DropTarget(DropTarget),
    /// Somebody has to decide about a file; see [`Files::Decide`].
    Exists(FileExists),
    /// This one did not arrive, and the transfer goes on.
    FileFailed(FileOutcome),
    /// What was shown there is not any more, for this reason; empty: somebody
    /// there has closed it.
    ShareEnded(String),
    /// Whether any are stored on the device for whoever sits here.
    Credentials(CredentialsState),
}

#[derive(Debug, Clone)]
pub enum Command {
    Say(ViewerMessage),
    /// This is wanted from now on, also after the connection was lost.
    Show(StartStream),
    /// Something was used here, for the session's record.
    Note(Happened),
    /// This was copied here.
    Copy(String),
    /// Or this picture, as PNG.
    CopyPicture(Vec<u8>),
    Files(Files),
    /// Show this at the device from now on; `None`: nothing.
    Share(Option<share::Shows>),
    /// Restart the device, in safe mode or not.
    Restart(bool),
    /// Go on with this version.
    NotNow,
    /// End the session, with this reason for its record.
    End(String),
}

/// What a session is, once the server has said.
struct Known {
    welcome: ViewerWelcome,
    agreed: Option<Agreed>,
    /// The device's half of what was agreed.
    key: Vec<u8>,
    /// The device restarts since then.
    restarting: Option<Instant>,
}

impl Known {
    /// How it is while the device is not there.
    fn apart(&self) -> State {
        if self.restarting.is_some() {
            State::Restarting
        } else {
            State::WaitingForDevice
        }
    }
}

/// What is wanted now.
struct Wanted(Mutex<StartStream>);

impl Wanted {
    fn get(&self) -> StartStream {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn set(&self, start: StartStream) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = start;
    }
}

enum End {
    Lost(String),
    Over(String),
}

/// Holds a session until it is over, which the last event says.
pub async fn run(
    options: Options,
    mut commands: mpsc::UnboundedReceiver<Command>,
    tell: impl Fn(Event) + Sync,
) {
    let line = Arc::new(Line::default());
    let notes = options.state.join("transfers");
    // Those of a viewer that did not get to its end.
    files::notes::sweep(&notes, None);
    let (say, mut events) = mpsc::unbounded_channel();
    let shares = share::Outlet::new(say.clone());
    let files = transfers::Worker::new(line.clone(), notes, say);
    let ways = Ways {
        line,
        files,
        shares,
    };
    let told = async {
        while let Some(event) = events.recv().await {
            tell(event);
        }
        std::future::pending().await
    };
    let reason = tokio::select! {
        reason = hold(&options, &ways, &mut commands, &tell) => reason,
        reason = told => reason,
    };
    // Nothing is left in part once the end is told.
    let _ = tokio::task::spawn_blocking(move || drop(ways)).await;
    while let Ok(event) = events.try_recv() {
        tell(event);
    }
    tell(Event::State(State::Ended(reason)));
}

/// What a session works with, whatever becomes of its connection.
struct Ways {
    line: Arc<Line<Say>>,
    files: transfers::Worker,
    shares: share::Outlet,
}

async fn hold(
    options: &Options,
    ways: &Ways,
    commands: &mut mpsc::UnboundedReceiver<Command>,
    tell: &(impl Fn(Event) + Sync),
) -> String {
    let half = match Half::generate() {
        Ok(half) => half,
        Err(e) => return e.to_string(),
    };
    tell(Event::State(State::Connecting));
    let wanted = Wanted(Mutex::new(options.start.clone()));
    let mut known = None;
    let mut until = Instant::now() + AWAY_LIMIT;
    let mut tries = 0;
    loop {
        let lost = {
            let once = once(
                options, ways, &wanted, &half, &mut known, commands, tell, &mut tries,
            );
            match once.await {
                End::Over(reason) => return reason,
                End::Lost(reason) => reason,
            }
        };
        ways.line.behind.apart();
        ways.shares.apart();
        // Without a session there is nothing to come back to: the ticket may
        // be used up.
        if known.is_none() {
            return lost;
        }
        if tries == 0 {
            until = Instant::now() + AWAY_LIMIT;
        }
        // The server waits as long for both.
        if let Some(since) = known.as_ref().and_then(|k| k.restarting) {
            until = until.max(since + RESTART_LIMIT);
        }
        tries += 1;
        if Instant::now() > until {
            return format!("The connection was lost: {lost}.");
        }
        tell(Event::State(State::Reconnecting(tries)));
        let again = sleep(if tries == 1 {
            Duration::ZERO
        } else {
            TRY_EVERY
        });
        tokio::pin!(again);
        loop {
            tokio::select! {
                () = &mut again => break,
                command = commands.recv() => match command {
                    Some(Command::End(reason)) => return reason,
                    None => return String::new(),
                    Some(Command::Show(start)) => wanted.set(start),
                    Some(Command::Files(f)) => ways.files.tell(transfers::Do::Want(f)),
                    Some(Command::Share(what)) => ways.shares.show(what),
                    // What is done now is not done later.
                    Some(_) => {}
                },
            }
        }
    }
}

async fn next(from: &mut Receiver) -> Result<WireFrame, String> {
    loop {
        let frame = from.next().await.map_err(|e| e.to_string())?;
        match WireFrame::read(frame) {
            Ok(Some(frame)) => return Ok(frame),
            Ok(None) => {}
            Err(_) => return Err("the server said something odd".into()),
        }
    }
}

async fn send(to: &mut Sender, message: impl Into<Relay>) -> Result<(), String> {
    to.send(message.into().to_frame())
        .await
        .map_err(|e| e.to_string())
}

/// One connection, for as long as it lasts.
#[allow(clippy::too_many_arguments)]
async fn once(
    options: &Options,
    ways: &Ways,
    wanted: &Wanted,
    half: &Half,
    known: &mut Option<Known>,
    commands: &mut mpsc::UnboundedReceiver<Command>,
    tell: &(impl Fn(Event) + Sync),
    tries: &mut u32,
) -> End {
    let (mut to, mut from) = match connect_viewer(&options.server_url).await {
        Ok(connection) => connection,
        Err(e) => return End::Lost(e.to_string()),
    };
    let who = match known {
        Some(k) => Who::Resume(Resume {
            session_id: k.welcome.session_id.clone(),
            secret: k.welcome.secret.clone(),
        }),
        None => Who::Ticket(options.ticket.clone()),
    };
    let mut hello = ViewerHello {
        who: Some(who),
        key: half.public().to_vec(),
        version: options.version.clone(),
        not_now: false,
        system: System::current().map_or("", System::as_str).to_owned(),
    };
    let welcome = loop {
        if let Err(e) = send(&mut to, hello.clone()).await {
            return End::Lost(e);
        }
        match timeout(HANDSHAKE_LIMIT, next(&mut from)).await {
            Ok(Ok(WireFrame::Relay(body))) => match body {
                relay::Body::ViewerWelcome(welcome) => break welcome,
                relay::Body::Ended(e) => return End::Over(e.reason),
                relay::Body::UpdateFirst(update) if !hello.not_now => {
                    tell(Event::State(State::UpdateOffered(update.version)));
                    loop {
                        match timeout(TICKET_GOOD_FOR, commands.recv()).await {
                            Ok(Some(Command::NotNow)) => break,
                            Ok(Some(
                                Command::Say(_)
                                | Command::Files(_)
                                | Command::Note(_)
                                | Command::Copy(_)
                                | Command::CopyPicture(_)
                                | Command::Share(_)
                                | Command::Restart(_),
                            )) => {}
                            Ok(Some(Command::Show(start))) => wanted.set(start),
                            Ok(Some(Command::End(reason))) => return End::Over(reason),
                            Ok(None) => return End::Over(String::new()),
                            Err(_) => {
                                let late =
                                    "The link has expired. Start the session again in Outpost.";
                                return End::Over(late.into());
                            }
                        }
                    }
                    tell(Event::State(State::Connecting));
                    hello.not_now = true;
                }
                _ => return End::Lost("the server said something odd".into()),
            },
            Ok(Ok(WireFrame::Sealed(..))) => {
                return End::Lost("the server said something odd".into());
            }
            Ok(Err(e)) => return End::Lost(e),
            Err(_) => return End::Lost("the server did not answer in time".into()),
        }
    };
    *tries = 0;
    let known = match known {
        Some(known) => {
            known.welcome = welcome;
            known
        }
        None => {
            tell(Event::Device(Device::of(&welcome, &options.server_url)));
            known.insert(Known {
                welcome,
                agreed: None,
                key: Vec::new(),
                restarting: None,
            })
        }
    };
    tell(Event::MayRestart(known.welcome.may_restart));
    tell(Event::State(known.apart()));
    let end = talk(
        ways, wanted, half, known, &mut to, &mut from, commands, tell,
    )
    .await;
    if let End::Over(reason) = &end {
        let ended = Ended {
            reason: reason.clone(),
            by_person: false,
        };
        let _ = timeout(GOODBYE, send(&mut to, ended)).await;
    }
    to.close().await;
    // Closing with something unread would take back what was said last.
    let _ = timeout(GOODBYE, async { while from.next().await.is_ok() {} }).await;
    end
}

/// Checks the device's half of the exchange: the server says which key the
/// device has, and the device signed this with it.
fn agree(half: &Half, welcome: &ViewerWelcome, key: &DeviceKey) -> Result<Agreed, String> {
    let device = PublicKey::from_bytes(&welcome.device_key).map_err(|e| e.to_string())?;
    SessionKey {
        session_id: &welcome.session_id,
        viewer: &half.public(),
        device: &key.key,
    }
    .verify(&device, &key.signature)
    .map_err(|_| "The device's key for this session is not signed by the device.")?;
    half.agree(Side::Viewer, &welcome.session_id, &key.key)
        .map_err(|e| e.to_string())
}

pub(crate) enum Say {
    Joined(Sealer),
    Apart,
    Now(ViewerMessage),
}

/// Carries both directions.
#[allow(clippy::too_many_arguments)]
async fn talk(
    ways: &Ways,
    wanted: &Wanted,
    half: &Half,
    known: &mut Known,
    to: &mut Sender,
    from: &mut Receiver,
    commands: &mut mpsc::UnboundedReceiver<Command>,
    tell: &(impl Fn(Event) + Sync),
) -> End {
    let Ways {
        line,
        files,
        shares,
    } = ways;
    let (say, mut said) = mpsc::unbounded_channel();
    line.begin(move |message| {
        let _ = say.send(message);
    });
    // The device is asked to have what it sends behind the pictures counted,
    // whatever is to be shown.
    let show = |start: StartStream| StartStream {
        counts_bulk: true,
        knows_no_picture: true,
        ..start
    };
    let write = async {
        let mut sealer: Option<Sealer> = None;
        let mut ping = Instant::now() + HEARTBEAT_EVERY;
        let mut ask = ping;
        let mut asked = 0;
        loop {
            let mut message: ViewerMessage = tokio::select! {
                biased;
                next = said.recv() => match next {
                    Some(Say::Joined(s)) => {
                        sealer = Some(s);
                        (ask, asked) = (Instant::now(), 0);
                        // Everything begins anew: whoever was gone has missed
                        // something.
                        show(wanted.get()).into()
                    }
                    Some(Say::Apart) => {
                        sealer = None;
                        continue;
                    }
                    Some(Say::Now(message)) => message,
                    None => return End::Lost("the connection ended".into()),
                },
                command = commands.recv() => match command {
                    Some(Command::Say(message)) => message,
                    Some(Command::Show(start)) => {
                        wanted.set(start.clone());
                        show(start).into()
                    }
                    // Not the device's business, but the server's.
                    Some(Command::Note(used)) => {
                        if let Err(e) = send(to, used).await {
                            return End::Lost(e);
                        }
                        continue;
                    }
                    // Instead of what was copied before.
                    Some(Command::Copy(copied)) => {
                        let parts = session::text::cut(copied);
                        line.behind.send(parts.map(Item::Clipboard));
                        continue;
                    }
                    Some(Command::CopyPicture(png)) => {
                        let blob = Blob {
                            kind: Kind::ClipboardPicture,
                            data: png.into(),
                            ..Blob::default()
                        };
                        line.behind.send(blob.cut().map(Item::Blob));
                        continue;
                    }
                    Some(Command::Files(wanted)) => {
                        files.tell(transfers::Do::Want(wanted));
                        continue;
                    }
                    Some(Command::Share(what)) => {
                        shares.show(what);
                        continue;
                    }
                    Some(Command::Restart(safe_mode)) => {
                        if let Err(e) = send(to, RestartWanted { safe_mode }).await {
                            return End::Lost(e);
                        }
                        continue;
                    }
                    Some(Command::NotNow) => continue,
                    Some(Command::End(reason)) => return End::Over(reason),
                    None => return End::Over(String::new()),
                },
                seen = line.next_seen(), if sealer.is_some() => seen.into(),
                () = sleep_until(ask), if sealer.is_some() => {
                    asked += 1;
                    ask = Instant::now() + if asked < 8 { ASK_AT_FIRST } else { ASK_EVERY };
                    TimeAsked { asked_us: now_us() }.into()
                }
                () = sleep_until(ping) => {
                    ping = Instant::now() + HEARTBEAT_EVERY;
                    if let Err(e) = send(to, Ping {}).await {
                        return End::Lost(e);
                    }
                    continue;
                }
                part = shares.next(), if sealer.is_some() => part,
                item = line.next_item(), if sealer.is_some() => item.from_viewer(),
            };
            // Nobody is there to hear it.
            let Some(sealer) = &mut sealer else { continue };
            let sealed = sealer.seal(&message);
            if let Some(viewer_message::Body::StoreCredentials(given)) = &mut message.body {
                given.user.zeroize();
                given.password.zeroize();
                given.domain.zeroize();
            }
            match sealed {
                Ok(frame) => {
                    if let Err(e) = to.send(frame).await {
                        return End::Lost(e.to_string());
                    }
                }
                Err(e) => return End::Over(e.to_string()),
            }
        }
    };
    let read = async {
        let mut opener: Option<Opener> = None;
        let mut coming = Coming::default();
        loop {
            match next(from).await {
                Err(e) => return End::Lost(e),
                Ok(WireFrame::Relay(body)) => match body {
                    // Another one is that of a device that has restarted.
                    relay::Body::DeviceKey(key) if known.key != key.key => {
                        match agree(half, &known.welcome, &key) {
                            Ok(agreed) => {
                                known.agreed = Some(agreed.after(known.agreed.as_ref()));
                                known.key = key.key;
                            }
                            Err(e) => return End::Over(e),
                        }
                    }
                    relay::Body::Restarting(_) => {
                        opener = None;
                        line.behind.apart();
                        shares.apart();
                        line.say(Say::Apart);
                        known.restarting.get_or_insert_with(Instant::now);
                        tell(Event::State(known.apart()));
                    }
                    relay::Body::RestartRefused(r) => {
                        let text = format!("The device was not restarted: {}.", r.reason);
                        tell(Event::Notice(text));
                    }
                    relay::Body::Joined(j) => {
                        let Some(agreed) = &mut known.agreed else {
                            return End::Over("The device has not said its key.".into());
                        };
                        match agreed.enter(j.epoch) {
                            Ok((sealer, o)) => {
                                opener = Some(o);
                                coming = Coming::default();
                                line.joined();
                                shares.joined();
                                line.say(Say::Joined(sealer));
                                files.tell(transfers::Do::Joined);
                                known.restarting = None;
                                tell(Event::State(State::Joined));
                            }
                            Err(e) => return End::Over(e.to_string()),
                        }
                    }
                    relay::Body::Apart(_) => {
                        opener = None;
                        line.behind.apart();
                        shares.apart();
                        line.say(Say::Apart);
                        tell(Event::State(known.apart()));
                    }
                    relay::Body::Ended(e) => return End::Over(e.reason),
                    _ => {}
                },
                Ok(WireFrame::Sealed(epoch, sealed)) => {
                    let Some(opener) = opener.as_mut().filter(|o| o.epoch() == epoch) else {
                        continue;
                    };
                    let opened = opener.open(sealed).map_err(|e| e.to_string());
                    let done = opened
                        .and_then(|m| DeviceMessage::decode(m).map_err(|e| e.to_string()))
                        .and_then(|m| coming.heard(m, ways, tell));
                    match done {
                        Ok(Some(answer)) => {
                            line.say(Say::Now(answer));
                        }
                        Ok(None) => {}
                        Err(e) => return End::Over(e),
                    }
                }
            }
        }
    };
    tokio::select! {
        end = write => end,
        end = read => end,
    }
}

/// What has arrived from the device so far.
#[derive(Default)]
struct Coming {
    assembler: Assembler,
    clock: Clock,
    texts: Texts,
    blobs: Blobs,
}

impl Coming {
    /// Tells what a message says, and returns what is to be answered.
    fn heard(
        &mut self,
        message: DeviceMessage,
        ways: &Ways,
        tell: &(impl Fn(Event) + Sync),
    ) -> Result<Option<ViewerMessage>, String> {
        use device_message::Body;
        let Ways {
            line,
            files,
            shares,
        } = ways;
        let receipt = line.taken.receipt(message.bulk_bytes());
        let received_us = now_us();
        match message.body {
            Some(Body::FramePart(part)) => {
                let Some(frame) = self.assembler.add(part).map_err(|e| e.to_string())? else {
                    return Ok(None);
                };
                let seen = FrameSeen {
                    display: frame.display,
                    number: frame.number,
                };
                tell(Event::Picture(Arrived {
                    times: self.ours(&frame.times),
                    received_us,
                    frame,
                }));
                return Ok(Some(seen.into()));
            }
            Some(Body::Displays(d)) => tell(Event::Displays(d.displays)),
            Some(Body::StreamStarted(s)) => tell(Event::Stream(s)),
            Some(Body::CursorShape(s)) => tell(Event::CursorShape(s)),
            Some(Body::CursorMoved(m)) => tell(Event::CursorMoved(m)),
            Some(Body::Time(t)) => {
                self.clock.answered(t.asked_us, t.answered_us, received_us);
                if let Some(round) = self.clock.round_trip() {
                    tell(Event::RoundTrip(round));
                }
            }
            Some(Body::InputDone(done)) => {
                let at = self.clock.ours(done.done_us);
                tell(Event::InputDone(done.number, at, done.refused));
            }
            Some(Body::Notice(n)) => tell(Event::Notice(n.text)),
            Some(Body::NoPicture(n)) if n.over => return Err(format!("{}.", n.reason)),
            Some(Body::NoPicture(n)) => tell(Event::NoPicture(n.reason, n.asked)),
            Some(Body::Usage(u)) => tell(Event::Usage(u)),
            Some(Body::Preview(p)) => tell(Event::Preview(p)),
            Some(Body::LogonSessions(s)) => tell(Event::LogonSessions(s)),
            Some(Body::Switches(s)) => tell(Event::Switches(s.states)),
            Some(Body::ClipboardPart(part)) => {
                if let Some(text) = self.texts.add(&part) {
                    tell(Event::Copied(text));
                }
            }
            Some(Body::SoundPart(mut part)) => {
                part.captured_us = self.clock.ours(part.captured_us).unwrap_or(received_us);
                tell(Event::Sound(part));
            }
            Some(Body::BlobPart(part)) => {
                if let Some(blob) = self.blobs.add(part) {
                    let (kind, number) = (blob.kind, blob.number);
                    tell(Event::Blob(blob));
                    if kind == Kind::Printed {
                        return Ok(Some(PrintedArrived { number }.into()));
                    }
                }
            }
            Some(Body::CredentialsState(state)) => tell(Event::Credentials(state)),
            Some(Body::Abilities(abilities)) => {
                line.behind.counted();
                shares.able(&abilities);
                tell(Event::Abilities(abilities));
            }
            Some(Body::ShareSeen(seen)) => shares.seen(seen.number),
            Some(Body::ShareKeyFrameWanted(_)) => shares.key_frame(),
            Some(Body::ShareEnded(ended)) => shares.ended(ended.reason),
            Some(Body::BulkSeen(seen)) => line.behind.seen(seen.bytes, received_us),
            Some(Body::Folder(folder)) => tell(Event::Folder(folder)),
            Some(Body::DropTarget(target)) => tell(Event::DropTarget(target)),
            Some(
                body @ (Body::FileBegin(_)
                | Body::FilePiece(_)
                | Body::FileEnd(_)
                | Body::AllSent(_)
                | Body::FileOutcome(_)
                | Body::GoOnFrom(_)
                | Body::FileExists(_)
                | Body::StopTransfer(_)),
            ) => files.tell(transfers::Do::Heard(body, receipt)),
            // Something newer than this viewer, or not for it.
            Some(Body::Paused(_) | Body::RestoreToken(_) | Body::AtDeviceTold(_)) | None => {}
        }
        Ok(None)
    }

    /// The device's times by our clock, once that is known. 0 stays 0: it
    /// says that there is none.
    fn ours(&self, times: &FrameTimes) -> Option<FrameTimes> {
        let ours = |t: i64| if t == 0 { Some(0) } else { self.clock.ours(t) };
        Some(FrameTimes {
            changed_us: ours(times.changed_us)?,
            captured_us: ours(times.captured_us)?,
            encoded_us: ours(times.encoded_us)?,
            sent_us: ours(times.sent_us)?,
            dropped: times.dropped,
        })
    }
}
