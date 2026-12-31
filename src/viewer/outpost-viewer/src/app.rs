// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A session and its windows.
//!
//! The windows' thread draws and hears people; the session's connection and
//! each display's decoder have threads of their own, and tell it with
//! [`Happened`].

use std::{
    collections::{HashMap, VecDeque},
    fs::File,
    io::BufWriter,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, mpsc::Sender},
    thread::JoinHandle,
    time::{Duration, Instant},
};

use capture::{Pixels, pattern};
use client::{
    Arrived, Command, Device, Event, Options, State,
    headless::Report,
    stats::{Record, Shown, Stats},
};
use session::{blob::Blob, timing::now_us};
use tokio::sync::mpsc::UnboundedSender;
use video::{Decoder, tiles::TileDecoder};
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalSize, PhysicalPosition, PhysicalSize},
    event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy, OwnedDisplayHandle},
    keyboard::{Key, NamedKey},
    platform::modifier_supplement::KeyEventExtModifierSupplement,
    window::{Window, WindowId},
};
use wire::remote::{
    Abilities, Can, Codec, CredentialsState, CursorMoved, CursorShape, Display, DropAsked,
    DropTarget, ForgetCredentials, InputTag, KeyFrameWanted, LockScreen, LogonSessions,
    PointerButton, PointerMoved, PointerWheel, Preview, ReleaseAll, SecureAttention,
    SendCredentials, SetSwitch, StartStream, StreamStarted, Switch, SwitchState, TypeText, Usage,
    ViewerMessage, What, blob_part, drop_target::Kind, pointer_button::Button,
};

use crate::{
    choice::{self, Choice, Memory, Spot},
    decode::{self, Decoded, Made, Work},
    draw::Gpu,
    hearing::Hearing,
    home, keys,
    pane::{COUNT_EVERY, Latest, Message, Pane, Scene, Shows},
    prints::{self, PrintWish},
    sharing::{self, ShareWish},
    shots::{self, ShotWish, To},
    transfers::{self, Next, Purpose, sentence},
    typing::{Counted, Typing, Why},
    ui::{
        credentials::{CredentialsWish, Form},
        information::Facts,
        overlay::Numbers,
        sound::SoundWish,
        toolbar::{self, View, Wish},
    },
};

/// How long a notice stays.
const NOTICE: Duration = Duration::from_secs(6);
/// More characters than this are only typed once somebody has said so.
const ASK_ABOVE: usize = 500;
const TOO_LONG: &str = "What is on the clipboard is longer than the 10,000 characters that can be \
                        typed.";
/// How long the device has to say what files were dropped onto.
const FALLS: Duration = Duration::from_secs(1);
/// How long the session gets to say goodbye when the window is closed.
const GOODBYE: Duration = Duration::from_secs(3);

/// What the other threads tell the windows'.
pub enum Happened {
    Session(Event),
    Made(Made),
    Key(window::Pressed),
    /// Something was copied on this computer.
    Copied(input::clipboard::Copied),
    /// Files were dropped onto one of the windows.
    Fell(input::clipboard::Dropped),
    /// These were picked on this computer, to be sent.
    Picked(Vec<PathBuf>),
    /// Into this folder here goes what is received.
    Placed(Vec<String>, PathBuf),
    /// Into this folder here go screenshots, and one is wanted at once.
    ShotsInto(PathBuf, bool),
    /// What of this computer can be shown at the device.
    Offers(Result<Vec<capture::Offer>, String>),
    /// Somebody shares from one of the viewers here, or nobody does any more.
    Shared(bool),
    /// This computer cannot play what the device does.
    NoSound(String),
    /// A screenshot was saved there, or not.
    Saved(Result<PathBuf, String>),
    /// What was printed at the device was printed here, unless somebody changed
    /// their mind, or not.
    Printed(u32, Result<bool, String>),
    /// It was saved here, or not.
    PrintSaved(Result<PathBuf, String>),
    /// Fetching the newer viewer came to this.
    Updated(Result<(), String>),
}

/// How a session is taken part in.
pub struct Plan {
    pub options: Options,
    pub record: Option<Record<BufWriter<File>>>,
    /// Opens with the Statistics overlay.
    pub statistics: bool,
    pub full_screen: bool,
    /// Every monitor but the first gets a window of its own, for measuring.
    pub pop_out: bool,
    /// Dropped onto the middle of the first picture, for tests.
    pub drop: Option<PathBuf>,
    /// When it is to close by itself, for measuring.
    pub until: Option<Instant>,
    /// Starts the viewer again after an update, with the same arguments.
    pub link: Vec<String>,
}

/// What somebody is asked before it is done.
enum Asking {
    /// Whether to end the session, with more than one window open.
    End,
    /// Whether to type this much.
    Type(String),
    /// Whether to restart the device, in safe mode or not.
    Restart(bool),
}

/// Files that were dropped, until it is known what onto.
struct Falling {
    request: u32,
    sources: Vec<PathBuf>,
    /// Nobody waits longer for the answer.
    until: Instant,
}

/// One display whose pictures arrive.
struct Screen {
    works: Sender<Work>,
    stream: StreamStarted,
    decoder: String,
}

pub struct App {
    plan: Plan,
    proxy: EventLoopProxy<Happened>,
    say: UnboundedSender<Command>,
    connection: Option<JoinHandle<()>>,
    commands: Option<tokio::sync::mpsc::UnboundedReceiver<Command>>,
    gpu: Option<Rc<Gpu>>,
    /// The first has the toolbar, and each of the others one display.
    panes: Vec<Pane>,
    /// The one that has the keyboard.
    focused: Option<WindowId>,
    /// Somebody gave the keyboard back to this computer.
    keys_freed: bool,
    /// The keys that are held in a window with the keyboard, where they come to
    /// windows.
    held: window::Held,
    /// What the windows are on.
    display: Option<OwnedDisplayHandle>,
    /// This desktop keeps some keys, which was said.
    keeps_keys: bool,
    /// Escape has closed a panel, and is still held.
    escaping: bool,
    /// The device's displays, as it arranges them.
    displays: Vec<Display>,
    choice: Choice,
    /// What the device was last asked for.
    wanted: StartStream,
    memory: Option<Memory>,
    /// The windows of the last time were opened again.
    restored: bool,
    screens: HashMap<u32, Screen>,
    latest: HashMap<u32, Latest>,
    /// Small ones of the displays that are not shown.
    previews: HashMap<u32, Latest>,
    /// The device's logon sessions.
    sessions: LogonSessions,
    /// How the device's switches are, as it said last.
    switches: Vec<SwitchState>,
    /// Nothing of this computer's mouse and keyboard is sent.
    suspended: bool,
    may_restart: bool,
    /// Since when the device restarts.
    restarting: Option<Instant>,
    /// This computer's, while there is a session.
    clipboard: Option<Box<dyn input::clipboard::Clipboard>>,
    pictures: u64,
    /// Why there are none now, and whether somebody at the device is asked.
    no_picture: Option<(String, bool)>,
    cursors: HashMap<u32, CursorMoved>,
    shape: Option<CursorShape>,
    /// What is asked in the first window.
    asking: Option<Asking>,
    files: transfers::State,
    /// What the device can do, as it says. None yet, or never from an older agent: that is what it can do then.
    abilities: Abilities,
    /// It has said so.
    greeted: bool,
    credentials: Option<CredentialsState>,
    /// These were just dropped onto a window, at this place in it.
    dropped: Vec<PathBuf>,
    dropped_at: Option<(WindowId, (f32, f32))>,
    /// Those the device is asked about: where they were dropped is a folder,
    /// or not.
    falling: Vec<Falling>,
    drops: u32,
    state: State,
    /// A newer viewer is being fetched.
    updating: bool,
    /// Its name.
    device: String,
    about: Device,
    sharing: sharing::State,
    /// Why nothing of this computer can be shown anywhere.
    no_sharing: Option<&'static str>,
    /// The windows here are left out of what is captured.
    left_out: bool,
    prints: prints::State,
    shots: shots::State,
    facts: Facts,
    /// While the device is heard, and how loud that is, in percent.
    hearing: Option<Hearing>,
    volume: u8,
    /// Since when there is a session.
    joined: Option<Instant>,
    notice: Option<(String, Instant)>,
    stats: Stats,
    numbers: Numbers,
    counted: Option<Instant>,
    round_trip: Option<i64>,
    usage: Usage,
    ours: Usage,
    used: Option<(Instant, Duration)>,
    /// Counts input, and when it was made, until the device has done it.
    inputs: u64,
    waiting: VecDeque<(u64, i64)>,
    keys: Counted,
    pub report: Report,
    began: i64,
    /// Why there is no window.
    pub trouble: Option<String>,
    /// The new viewer was put in place, and is to be started.
    pub start_again: bool,
}

impl App {
    pub fn new(plan: Plan, proxy: EventLoopProxy<Happened>) -> Self {
        let (say, commands) = tokio::sync::mpsc::unbounded_channel();
        Self {
            wanted: plan.options.start.clone(),
            plan,
            proxy,
            say,
            connection: None,
            commands: Some(commands),
            gpu: None,
            panes: Vec::new(),
            focused: None,
            keys_freed: false,
            held: window::Held::default(),
            display: None,
            keeps_keys: false,
            escaping: false,
            displays: Vec::new(),
            choice: Choice::default(),
            memory: None,
            restored: false,
            screens: HashMap::new(),
            latest: HashMap::new(),
            no_picture: None,
            previews: HashMap::new(),
            sessions: LogonSessions::default(),
            switches: Vec::new(),
            suspended: false,
            may_restart: false,
            restarting: None,
            clipboard: None,
            pictures: 0,
            cursors: HashMap::new(),
            shape: None,
            asking: None,
            files: transfers::State::default(),
            abilities: Abilities::default(),
            greeted: false,
            credentials: None,
            dropped: Vec::new(),
            dropped_at: None,
            falling: Vec::new(),
            drops: 0,
            state: State::Connecting,
            updating: false,
            device: String::new(),
            about: Device::default(),
            prints: prints::State::default(),
            shots: shots::State::into(choice::shots_folder()),
            facts: Facts::default(),
            hearing: None,
            sharing: sharing::State::default(),
            no_sharing: capture::cannot_share(),
            left_out: false,
            volume: 100,
            joined: None,
            notice: None,
            stats: Stats::default(),
            numbers: Numbers::default(),
            counted: None,
            round_trip: None,
            usage: Usage::default(),
            ours: Usage::default(),
            used: None,
            inputs: 0,
            waiting: VecDeque::new(),
            keys: Counted::default(),
            report: Report::default(),
            began: now_us(),
            trouble: None,
            start_again: false,
        }
    }

    /// What this viewer was started with.
    pub fn link(&self) -> &[String] {
        &self.plan.link
    }

    /// Opens a window, at this spot if it can be seen there.
    fn open(
        &mut self,
        event_loop: &ActiveEventLoop,
        shows: Shows,
        spot: Option<Spot>,
    ) -> Result<(), String> {
        let main = self.panes.is_empty();
        let mut attributes =
            home::window("Outpost").with_min_inner_size(LogicalSize::new(480.0, 320.0));
        let seen = |s: &Spot| {
            event_loop.available_monitors().any(|m| {
                let (at, size) = (m.position(), m.size());
                s.is_on((at.x, at.y), (size.width, size.height))
            })
        };
        attributes = match spot.filter(seen) {
            Some(spot) => attributes
                .with_position(PhysicalPosition::new(spot.x, spot.y))
                .with_inner_size(PhysicalSize::new(spot.width, spot.height)),
            None => attributes.with_inner_size(LogicalSize::new(1280.0, 760.0)),
        };
        let window = event_loop
            .create_window(attributes)
            .map(Arc::new)
            .map_err(|e| format!("There is no window: {e}."))?;
        let (gpu, surface) = if let Some(gpu) = &self.gpu {
            (gpu.clone(), gpu.surface(&window)?)
        } else {
            let display = self
                .display
                .clone()
                .unwrap_or(event_loop.owned_display_handle());
            let (gpu, surface) = Gpu::new(&window, &display)?;
            (self.gpu.insert(Rc::new(gpu)).clone(), surface)
        };
        let view = View {
            statistics: main && self.plan.statistics,
            full_screen: main && self.plan.full_screen,
            ..View::default()
        };
        let mut pane = Pane::new(gpu, surface, window, shows, main, view)?;
        pane.keyboard = self.keyboard(&pane.window);
        if let Some(shape) = &self.shape {
            pane.shape(shape.clone());
        }
        self.panes.push(pane);
        self.leave_out();
        Ok(())
    }

    fn keyboard(&mut self, window: &Window) -> Option<window::Keyboard> {
        let handle = window::handle(window)?;
        let display = Box::new(self.display.clone()?);
        let proxy = self.proxy.clone();
        let keyboard = window::Keyboard::new(display, handle, move |pressed| {
            let _ = proxy.send_event(Happened::Key(pressed));
        });
        keyboard
            .inspect_err(|e| self.notice = Some((format!("{e}."), Instant::now())))
            .ok()
    }

    /// Leaves the windows here out of what somebody shares, or no longer.
    fn leave_out(&self) {
        for pane in &self.panes {
            if !window::handle(&*pane.window).is_some_and(|w| window::leave_out(w, self.left_out)) {
                tracing::warn!("a window is not left out of what is shared");
            }
        }
    }

    /// Begins the session, once there is a window to show it in.
    fn connect(&mut self) {
        let Some(commands) = self.commands.take() else {
            return;
        };
        let proxy = self.proxy.clone();
        let hear = Box::new(move |copied| {
            let _ = proxy.send_event(Happened::Copied(copied));
        });
        let proxy = self.proxy.clone();
        let fell = Box::new(move |dropped| {
            let _ = proxy.send_event(Happened::Fell(dropped));
        });
        if let Some(display) = self.display.clone() {
            match input::clipboard::open_for(Box::new(display), hear, fell) {
                Ok(clipboard) => self.clipboard = Some(clipboard),
                Err(e) => self.say_notice(format!("The clipboard is not shared: {e}.")),
            }
        }
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let mut was = false;
            loop {
                let is = window::is_shared();
                if is != was && proxy.send_event(Happened::Shared(is)).is_err() {
                    return;
                }
                was = is;
                std::thread::sleep(sharing::LOOK_EVERY);
            }
        });
        let (options, proxy) = (self.plan.options.clone(), self.proxy.clone());
        self.connection = Some(std::thread::spawn(move || {
            let tell = |event| {
                let _ = proxy.send_event(Happened::Session(event));
            };
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            match runtime {
                Ok(runtime) => runtime.block_on(client::run(options, commands, tell)),
                Err(e) => tell(Event::State(State::Ended(e.to_string()))),
            }
        }));
    }

    fn tell(&self, message: impl Into<ViewerMessage>) {
        let _ = self.say.send(Command::Say(message.into()));
    }

    /// Numbers a piece of input, so that its delay is known.
    fn tag(&mut self) -> Option<InputTag> {
        self.inputs += 1;
        let at_us = now_us();
        self.waiting.push_back((self.inputs, at_us));
        // Those the device never did, as when the connection was lost.
        while self.waiting.len() > 1000 {
            self.waiting.pop_front();
        }
        Some(InputTag {
            number: self.inputs,
            at_us,
        })
    }

    fn redraw(&mut self) {
        for pane in &mut self.panes {
            pane.redraw(Duration::ZERO);
        }
    }

    fn say_notice(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), Instant::now()));
        self.redraw();
    }

    fn scene<'a>(&'a self, message: Option<&'a Message>, hint: Option<Why>) -> Scene<'a> {
        Scene {
            hint: hint.map(Why::text),
            displays: &self.displays,
            popped: &self.choice.popped,
            latest: &self.latest,
            previews: &self.previews,
            quality: self.wanted.quality(),
            sessions: &self.sessions,
            suspended: self.suspended,
            keeps_keys: self.keeps_keys,
            may_restart: self.may_restart,
            switches: &self.switches,
            cursors: &self.cursors,
            joined: self.state == State::Joined,
            message,
            notice: self.notice.as_ref().map(|(text, _)| text.as_str()),
            numbers: &self.numbers,
            files: &self.files,
            abilities: &self.abilities,
            credentials: self.credentials.as_ref(),
            device: &self.device,
            sharing: &self.sharing,
            no_sharing: self.no_sharing,
            prints: &self.prints,
            shots: &self.shots,
            shot_of: self.shot_of(),
            facts: &self.facts,
            volume: self.volume,
        }
    }

    /// Why the device cannot do something, for people.
    fn cannot(&self, can: Can) -> Option<&str> {
        if self.state == State::Joined {
            self.abilities.unavailable(can)
        } else {
            Some("The device is not there.")
        }
    }

    /// Whether it is worth asking the device for this: it can, or has not said yet
    /// whether it can.
    fn may(&self, can: Can) -> bool {
        self.state == State::Joined && (self.cannot(can).is_none() || self.abilities.is_unsaid(can))
    }

    /// Asks the device for all of this from now on, if it is anything new.
    fn ask(&mut self, wanted: StartStream) {
        if wanted != self.wanted {
            self.wanted = wanted.clone();
            let _ = self.say.send(Command::Show(wanted));
        }
    }

    /// Asks the device for just what the windows show, if that has changed.
    fn want(&mut self) {
        let (all, displays) = self.choice.wanted(&self.displays);
        self.ask(StartStream {
            all,
            displays,
            ..self.wanted.clone()
        });
        // What is not shown any more is not kept either.
        let shown = |id: &u32| self.wanted.all || self.wanted.displays.contains(id);
        let there = |id: &u32| self.displays.iter().any(|d| d.id == *id);
        self.screens.retain(|id, _| shown(id) && there(id));
        let screens = &self.screens;
        self.latest.retain(|id, _| screens.contains_key(id));
        self.cursors.retain(|id, _| screens.contains_key(id));
        self.previews.retain(|id, _| there(id));
        // Where the pointer is on which display.
        let displays = (self.displays.clone(), self.choice.popped.clone());
        for pane in &mut self.panes {
            pane.follow(&displays.0, &displays.1);
        }
        self.titles();
        self.redraw();
    }

    fn titles(&self) {
        for pane in &self.panes {
            let title = match pane.shows {
                _ if self.device.is_empty() => continue,
                Shows::One(id) if !pane.main => {
                    let number = self.displays.iter().position(|d| d.id == id).unwrap_or(0) + 1;
                    format!("{} – Monitor {number} – Outpost", self.device)
                }
                _ => format!("{} – Outpost", self.device),
            };
            pane.window.set_title(&title);
        }
    }

    /// The device has these displays now.
    fn desktop(&mut self, displays: Vec<Display>, event_loop: &ActiveEventLoop) {
        let numbers: Vec<u32> = self.displays.iter().map(|d| d.id).collect();
        self.displays = displays;
        for gone in self.choice.follow(&self.displays) {
            self.panes.retain(|p| p.main || p.shows != Shows::One(gone));
            let number = numbers.iter().position(|id| *id == gone).unwrap_or(0) + 1;
            self.say_notice(format!(
                "Monitor {number} is not there any more, so its window was closed."
            ));
        }
        if !std::mem::replace(&mut self.restored, true) {
            let known = if self.plan.pop_out {
                self.displays.iter().skip(1).map(|d| (d.id, None)).collect()
            } else {
                let popped = self.memory.as_ref().map(Memory::popped).unwrap_or_default();
                let popped = popped.into_iter().map(|(id, spot)| (id, Some(spot)));
                popped.collect::<Vec<_>>()
            };
            // One alone is not taken out of the only window it could be in.
            for (id, spot) in known {
                if self.displays.len() > 1 && self.displays.iter().any(|d| d.id == id) {
                    self.pop_out(id, spot, event_loop);
                }
            }
        }
        self.show_in_main();
    }

    /// The first window shows what was chosen for it.
    fn show_in_main(&mut self) {
        if let Some(main) = self.panes.first_mut() {
            main.shows = self.choice.shows;
        }
        self.want();
    }

    fn pop_out(&mut self, display: u32, spot: Option<Spot>, event_loop: &ActiveEventLoop) {
        if !self.choice.pop_out(display) {
            return;
        }
        if let Err(e) = self.open(event_loop, Shows::One(display), spot) {
            self.choice.put_back(display);
            self.say_notice(e);
        }
        self.show_in_main();
        self.remember();
    }

    /// Closes a display's own window.
    fn put_back(&mut self, display: u32) {
        self.choice.put_back(display);
        self.panes
            .retain(|p| p.main || p.shows != Shows::One(display));
        if let Some(memory) = &self.memory {
            memory.forget(display);
        }
        self.show_in_main();
    }

    /// Where the monitors' own windows are, for the next time.
    fn remember(&self) {
        let Some(memory) = self.memory.as_ref().filter(|_| !self.plan.pop_out) else {
            return;
        };
        for pane in &self.panes {
            let (Shows::One(id), false) = (pane.shows, pane.main) else {
                continue;
            };
            // Full screen, it is where it would be without.
            if pane.view.full_screen || pane.window.is_minimized() == Some(true) {
                continue;
            }
            if let Ok(at) = pane.window.outer_position() {
                let size = pane.window.inner_size();
                let (x, y) = (at.x, at.y);
                let (width, height) = (size.width, size.height);
                memory.keep(
                    id,
                    Spot {
                        x,
                        y,
                        width,
                        height,
                    },
                );
            }
        }
    }

    fn session(&mut self, event: Event, event_loop: &ActiveEventLoop) {
        match event {
            Event::State(state) => {
                tracing::info!(?state, "the session");
                match &state {
                    State::Joined if self.state != State::Joined => {
                        if self.report.pictures == 0 {
                            self.say_notice("Ctrl+Alt+Shift+Q gives the keyboard back.");
                        }
                    }
                    State::Restarting => {
                        self.no_picture = None;
                        self.restarting.get_or_insert_with(Instant::now);
                        self.asking = None;
                        // Whatever was open there is gone.
                        self.switches.clear();
                        self.ask(StartStream {
                            windows_session: 0,
                            ..self.wanted.clone()
                        });
                    }
                    State::Ended(reason) => {
                        self.report.ended.clone_from(reason);
                        self.asking = None;
                        self.files.over();
                        self.shots.over();
                        self.hearing = None;
                        self.sharing.now = None;
                        for pane in &mut self.panes {
                            pane.form = None;
                        }
                    }
                    _ => {}
                }
                if state == State::Joined {
                    self.restarting = None;
                    self.joined.get_or_insert_with(Instant::now);
                    for wanted in self.shots.again() {
                        self.tell(wanted);
                    }
                }
                self.state = state;
                // Whatever is held there was let go of by the device.
                for pane in &mut self.panes {
                    pane.pressed.clear();
                }
            }
            Event::Device(device) => {
                self.device.clone_from(&device.name);
                self.memory = Memory::of(&device.id);
                self.about = device;
                self.files.last = self.memory.as_ref().and_then(Memory::folder);
                self.titles();
            }
            Event::MayRestart(may) => self.may_restart = may,
            Event::Displays(displays) => {
                self.no_picture = None;
                self.desktop(displays, event_loop);
            }
            Event::Stream(stream) => self.stream(stream),
            Event::Picture(arrived) => return self.arrived(arrived),
            // Whichever display it is on, there is one cursor.
            Event::CursorShape(shape) => {
                for pane in &mut self.panes {
                    pane.shape(shape.clone());
                }
                self.shape = Some(shape);
            }
            Event::CursorMoved(at) => {
                self.cursors.insert(at.display, at);
            }
            Event::InputDone(number, at, refused) => {
                if self.keys.done(number, refused) {
                    tracing::debug!(tag = number, refused, "the device has dealt with a key");
                    self.report.keys = Some(self.keys.text());
                }
                while let Some((n, made)) = self.waiting.pop_front_if(|(n, _)| *n <= number) {
                    if let Some(at) = at.filter(|_| n == number) {
                        self.stats.input_done(now_us(), (at - made).max(0));
                        self.report.input.push((at - made).max(0));
                    }
                }
                return;
            }
            Event::Preview(preview) => self.preview(&preview),
            Event::LogonSessions(sessions) => {
                // One that has ended is not waited for, whoever has its number
                // next.
                let wanted = self.wanted.windows_session;
                if wanted != 0 && !sessions.sessions.iter().any(|s| s.id == wanted) {
                    self.ask(StartStream {
                        windows_session: 0,
                        ..self.wanted.clone()
                    });
                }
                self.sessions = sessions;
            }
            Event::Switches(switches) => {
                for s in switches.iter().filter(|s| !s.ended.is_empty()) {
                    let name = toolbar::name(s.switch());
                    self.say_notice(format!("{name} is off: {}", sentence(&s.ended)));
                }
                self.switches = switches;
                self.hear();
            }
            Event::Copied(text) => {
                if let Some(clipboard) = &self.clipboard {
                    clipboard.put(input::clipboard::Put::Text(text));
                }
                return;
            }
            Event::Sound(part) => {
                if let Some(hearing) = &self.hearing {
                    hearing.take(part);
                }
                return;
            }
            Event::Blob(blob) => self.came(blob),
            Event::Abilities(abilities) => {
                self.abilities = abilities;
                self.greeted = true;
            }
            Event::Credentials(state) => {
                if !state.trouble.is_empty() {
                    let text = format!("That did not work: {}.", state.trouble);
                    self.say_notice(text);
                }
                self.credentials = Some(state);
            }
            Event::ShareEnded(reason) => {
                self.sharing.now = None;
                self.say_notice(if reason.is_empty() {
                    "Your screen is not shown any more: it was closed at the device.".into()
                } else {
                    format!("Your screen is not shown any more: {}", sentence(&reason))
                });
            }
            Event::Transfer(transfer) => self.files.transfer(transfer),
            Event::DropTarget(target) => self.landed(target),
            Event::FileFailed(outcome) => self.files.failed(&outcome),
            Event::Exists(exists) => self.files.exists(exists),
            Event::Folder(folder) => {
                if let Some(next) = self.files.folder(folder) {
                    self.next(next);
                }
            }
            Event::NoPicture(reason, asked) => {
                self.report.notices.push(reason.clone());
                self.no_picture = Some((reason, asked));
                self.latest.clear();
            }
            Event::Notice(text) => {
                self.report.notices.push(text.clone());
                self.say_notice(text);
            }
            Event::Usage(usage) => {
                self.report.usage.push(usage);
                self.usage = usage;
                return;
            }
            Event::RoundTrip(round) => {
                self.report.round_trip_us = round;
                self.round_trip = Some(round);
                return;
            }
        }
        self.redraw();
    }

    fn next(&mut self, next: Next) {
        match next {
            Next::Ask(asked) => self.tell(asked),
            Next::Do(files) => {
                let _ = self.say.send(Command::Files(files));
            }
            Next::Remember(folder) => {
                if let Some(memory) = &self.memory {
                    memory.keep_folder(&folder);
                }
            }
            Next::PickFiles => self.pick("Send Files", |d| d.pick_files().map(Happened::Picked)),
            Next::PickFolder => self.pick("Send Folder", |d| {
                d.pick_folder().map(|f| Happened::Picked(vec![f]))
            }),
            Next::PickPlace(sources) => self.pick("Receive into", |d| {
                d.pick_folder().map(|f| Happened::Placed(sources, f))
            }),
            Next::Reveal(path) => {
                if let Err(e) = window::reveal(&path) {
                    self.say_notice(format!("The folder cannot be shown: {e}."));
                }
            }
        }
    }

    /// Asks for something on this computer, in the system's own dialog, while the
    /// session goes on.
    fn pick(
        &self,
        title: &str,
        ask: impl FnOnce(rfd::FileDialog) -> Option<Happened> + Send + 'static,
    ) {
        let mut dialog = rfd::FileDialog::new().set_title(title);
        if let Some(pane) = self.panes.first() {
            dialog = dialog.set_parent(&*pane.window);
        }
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            if let Some(picked) = ask(dialog) {
                let _ = proxy.send_event(picked);
            }
        });
    }

    /// Plays what comes for as long as the device's sound is on.
    fn hear(&mut self) {
        let mut switches = self.switches.iter();
        let on = switches.any(|s| s.switch() == Switch::Sound && s.on);
        if !on {
            self.hearing = None;
        } else if self.hearing.is_none() {
            let proxy = self.proxy.clone();
            let failed = move |reason| {
                let _ = proxy.send_event(Happened::NoSound(reason));
            };
            self.hearing = Some(Hearing::begin(f32::from(self.volume) / 100.0, failed));
        }
    }

    fn sound(&mut self, wish: SoundWish) {
        match wish {
            SoundWish::Hear(on) => self.tell(SetSwitch {
                switch: Switch::Sound.into(),
                on,
            }),
            SoundWish::Volume(volume) => {
                self.volume = volume;
                if let Some(hearing) = &self.hearing {
                    hearing.set_volume(f32::from(volume) / 100.0);
                }
            }
        }
        self.redraw();
    }

    /// The monitor a screenshot is taken of: the chosen one, or what is looked
    /// at.
    fn shot_of(&self) -> u32 {
        let there = |id: &u32| self.displays.iter().any(|d| d.id == *id);
        let shown = match self.choice.shows {
            Shows::One(id) => Some(id),
            Shows::All => None,
        };
        let primary = self.displays.iter().find(|d| d.primary);
        let first = primary.or(self.displays.first()).map(|d| d.id);
        let chosen = self.shots.display.filter(there);
        chosen.or(shown).or(first).unwrap_or(0)
    }

    fn share(&mut self, wish: ShareWish) {
        match wish {
            ShareWish::Look => {
                let proxy = self.proxy.clone();
                // A thread with windows cannot look at all of the desktop.
                std::thread::spawn(move || {
                    let offers = capture::offers().map_err(|e| e.to_string());
                    let _ = proxy.send_event(Happened::Offers(offers));
                });
            }
            ShareWish::Begin(offer) => match sharing::Own::new(offer.what) {
                Ok(own) => {
                    let shows = client::share::Shows(std::sync::Arc::new(own));
                    let _ = self.say.send(Command::Share(Some(shows)));
                    self.sharing.now = Some(offer);
                }
                Err(e) => {
                    self.say_notice(format!("Your screen cannot be shared: {}", sentence(&e)));
                }
            },
            ShareWish::End => {
                let _ = self.say.send(Command::Share(None));
                self.sharing.now = None;
            }
        }
        self.redraw();
    }

    fn shot(&mut self, wish: ShotWish) {
        match (wish, self.shots.folder.clone()) {
            (ShotWish::Of(display), _) => self.shots.display = Some(display),
            (ShotWish::ToClipboard, _) => self.take_shot(To::Clipboard),
            (ShotWish::ToFile, Some(folder)) if folder.is_dir() => {
                self.take_shot(To::Folder(folder));
            }
            (ShotWish::ToFile | ShotWish::ChooseFolder, _) => {
                let at_once = wish == ShotWish::ToFile;
                self.pick("Save screenshots in", move |d| {
                    d.pick_folder().map(|f| Happened::ShotsInto(f, at_once))
                });
            }
        }
        self.redraw();
    }

    fn take_shot(&mut self, to: To) {
        let wanted = self.shots.wants(self.shot_of(), to);
        self.tell(wanted);
    }

    /// Something has arrived whole.
    fn came(&mut self, blob: Blob) {
        match blob.kind {
            blob_part::Kind::ClipboardPicture => {
                if let Some(clipboard) = &self.clipboard {
                    clipboard.put(input::clipboard::Put::Picture(blob.data.into()));
                }
            }
            blob_part::Kind::Screenshot => {
                let Some((display, to)) = self.shots.came(blob.number) else {
                    return;
                };
                let _ = self.say.send(Command::Note(wire::remote::Happened {
                    what: What::Screenshot.into(),
                    ..wire::remote::Happened::default()
                }));
                match to {
                    To::Clipboard => {
                        if let Some(clipboard) = &self.clipboard {
                            clipboard.put(input::clipboard::Put::Picture(blob.data.into()));
                            self.say_notice("The screenshot is on the clipboard.");
                        }
                    }
                    To::Folder(folder) => {
                        let monitor = self.displays.iter().position(|d| d.id == display);
                        let (device, proxy) = (self.device.clone(), self.proxy.clone());
                        std::thread::spawn(move || {
                            let now = time::OffsetDateTime::now_local()
                                .unwrap_or_else(|_| time::OffsetDateTime::now_utc());
                            let number = monitor.unwrap_or(0) + 1;
                            let saved = shots::save(&folder, &device, number, now, &blob.data);
                            let saved = saved.map_err(|e| e.to_string());
                            let _ = proxy.send_event(Happened::Saved(saved));
                        });
                    }
                }
            }
            blob_part::Kind::Printed => {
                if self.prints.came(blob) {
                    self.say_notice("Something was printed at the device.");
                }
            }
            blob_part::Kind::Unspecified => {}
        }
    }

    fn print(&mut self, wish: PrintWish) {
        match wish {
            PrintWish::Discard(number) => self.prints.discard(number),
            PrintWish::Print(number) => {
                let owner = self.panes.first().and_then(|p| window::handle(&*p.window));
                let Some(print) = self.prints.find(number) else {
                    return;
                };
                print.busy = true;
                let (pdf, name) = (print.pdf.clone(), print.name.clone());
                let proxy = self.proxy.clone();
                std::thread::spawn(move || {
                    let done = window::print(&pdf, &name, owner.unwrap_or(0));
                    let done = done.map_err(|e| e.to_string());
                    let _ = proxy.send_event(Happened::Printed(number, done));
                });
            }
            PrintWish::Save(number) => {
                let Some(print) = self.prints.find(number) else {
                    return;
                };
                let (pdf, name) = (print.pdf.clone(), shots::fits(&print.name));
                self.pick("Save as PDF", move |d| {
                    let d = d.add_filter("PDF", &["pdf"]);
                    let path = d.set_file_name(format!("{name}.pdf")).save_file()?;
                    let saved = std::fs::write(&path, pdf);
                    let saved = saved.map(|()| path).map_err(|e| e.to_string());
                    Some(Happened::PrintSaved(saved))
                });
            }
        }
        self.redraw();
    }

    /// Opens the device's page in the web browser.
    fn open_page(&mut self) {
        let Some(page) = &self.about.page else { return };
        if let Err(e) = window::open_address(page) {
            self.say_notice(format!("The page cannot be opened: {e}."));
        }
    }

    /// Files were dropped onto a window: asks the device what is there.
    fn fall(&mut self, sources: Vec<PathBuf>) {
        let at = self.dropped_at.take();
        let pane = at.and_then(|(id, _)| self.panes.iter().find(|p| p.window.id() == id));
        let pixel = pane.zip(at).and_then(|(p, (_, at))| p.pixel_at(at));
        let can = self.may(Can::DropTargets);
        let Some((display, x, y)) = pixel.filter(|_| can) else {
            let on = pane
                .zip(at)
                .map(|(p, (_, at))| (p.desk.displays.len(), p.placed.at, p.layer_at(at)));
            tracing::debug!(
                can,
                ?at,
                ?on,
                "files fell where the device is not asked about"
            );
            return self.send(sources);
        };
        self.drops += 1;
        let request = self.drops;
        self.falling.push(Falling {
            request,
            sources,
            until: Instant::now() + FALLS,
        });
        self.tell(DropAsked {
            request,
            display,
            x,
            y,
        });
    }

    /// The device has said what they were dropped onto. After its time was up
    /// that is of no use any more.
    fn landed(&mut self, target: DropTarget) {
        let mut falling = self.falling.iter();
        let Some(i) = falling.position(|f| f.request == target.request) else {
            return;
        };
        let sources = self.falling.remove(i).sources;
        tracing::debug!(kind = ?target.kind(), "the device says what files fell onto");
        if target.kind() == Kind::Nowhere || target.folder.is_empty() {
            return self.send(sources);
        }
        if target.kind() == Kind::Desktop {
            self.files.desktop = Some(target.folder.clone());
        }
        self.next(Next::Do(client::Files::Send(sources, target.folder)));
    }

    /// Asks for the folder on the device to put these into.
    fn send(&mut self, sources: Vec<PathBuf>) {
        if let Some(why) = self.cannot(Can::Files).map(str::to_owned) {
            return self.say_notice(why);
        }
        let next = self.files.browse(Purpose::Send(sources));
        if let Some(main) = self.panes.first_mut() {
            main.strip.close();
            main.window.focus_window();
        }
        self.next(next);
        self.redraw();
    }

    fn credentials(&mut self, wish: CredentialsWish) {
        let main = self.panes.first_mut();
        match wish {
            CredentialsWish::Prompt => {
                if let Some(main) = main {
                    main.form = Some(Form::default());
                }
            }
            CredentialsWish::Cancel => {
                if let Some(main) = main {
                    main.form = None;
                }
            }
            CredentialsWish::Store => {
                if let Some(mut form) = main.and_then(|m| m.form.take()) {
                    self.tell(form.take());
                }
            }
            CredentialsWish::Send => self.tell(SendCredentials {}),
            CredentialsWish::Forget => self.tell(ForgetCredentials {}),
        }
        self.redraw();
    }

    fn pane_of(&mut self, display: u32) -> Option<&mut Pane> {
        self.panes.iter_mut().find(|p| p.has_display(display))
    }

    /// Another stream begins for a display.
    fn stream(&mut self, stream: StreamStarted) {
        self.report.stream = Some(stream.clone());
        let Some(gpu) = &self.gpu else { return };
        gpu.forget(stream.display);
        let display = stream.display;
        if let Some(screen) = self.screens.get_mut(&display) {
            screen.stream = stream.clone();
        } else {
            let proxy = self.proxy.clone();
            let works = decode::start(gpu.bench(), move |made| {
                let _ = proxy.send_event(Happened::Made(made));
            });
            self.screens.insert(
                display,
                Screen {
                    works,
                    stream: stream.clone(),
                    decoder: String::new(),
                },
            );
        }
        let _ = self.screens[&display].works.send(Work::Stream(stream));
    }

    /// Takes a small picture, to choose by.
    fn preview(&mut self, preview: &Preview) {
        let Some(gpu) = &self.gpu else { return };
        let picture = TileDecoder::new(preview.width, preview.height)
            .and_then(|mut d| d.decode(&preview.data))
            .map(|p| p.and_then(|p| p.to_memory().ok()));
        let bitmap = match picture {
            Ok(Some(bitmap)) => bitmap,
            Ok(None) => return,
            Err(error) => {
                tracing::debug!(%error, "a small picture that cannot be read");
                return;
            }
        };
        self.pictures += 1;
        // A new one each time: the one before may be on its way to the screen.
        let latest = Latest {
            count: self.pictures,
            texture: Some(gpu.write_to(None, &bitmap)),
            pixels: Pixels::Memory(bitmap),
        };
        self.previews.insert(preview.display, latest);
    }

    fn arrived(&mut self, arrived: Arrived) {
        if let Some(screen) = self.screens.get(&arrived.frame.display) {
            let _ = screen.works.send(Work::Picture(arrived));
        }
    }

    /// Takes a picture, to be drawn from now on.
    fn take(&mut self, decoded: Decoded) -> Result<(), String> {
        let display = decoded.display;
        // It may have been decoded after its display was given up.
        let (Some(gpu), true) = (&self.gpu, self.screens.contains_key(&display)) else {
            return Ok(());
        };
        let texture = gpu.texture(&decoded)?;
        self.pictures += 1;
        let latest = Latest {
            count: self.pictures,
            texture,
            pixels: decoded.pixels,
        };
        self.latest.insert(display, latest);
        if let Some(pane) = self.pane_of(display) {
            pane.take(display, decoded.way);
        }
        Ok(())
    }

    fn made(&mut self, made: Made) {
        match made {
            Made::Decoder {
                display,
                name,
                hardware,
            } => {
                let kind = if hardware { "hardware" } else { "software" };
                let decoder = format!("{name} ({kind})");
                self.report.decoder.clone_from(&decoder);
                if let Some(screen) = self.screens.get_mut(&display) {
                    screen.decoder = decoder;
                }
            }
            Made::Picture(decoded) => {
                if let Err(e) = self.take(*decoded) {
                    self.say_notice(format!("The picture cannot be shown: {e}."));
                }
            }
            Made::KeyFrameWanted(display) => self.tell(KeyFrameWanted { display }),
            Made::Failed(reason) => self.say_notice(reason),
            Made::NoH264(reason) => {
                let own = vec![Codec::Tiles.into()];
                if self.wanted.codecs != own {
                    tracing::warn!(reason, "H.264 cannot be decoded here");
                    self.ask(StartStream {
                        codecs: own,
                        ..self.wanted.clone()
                    });
                }
            }
        }
    }

    /// Types this computer's clipboard on the device.
    fn type_clipboard(&mut self) {
        use input::clipboard::Copied;
        let Some(clipboard) = &self.clipboard else {
            return self.say_notice("This computer's clipboard cannot be read.");
        };
        let text = match clipboard.read() {
            Ok(Some(Copied::Text(text))) if !text.is_empty() => text,
            Ok(Some(Copied::TooLarge)) => return self.say_notice(TOO_LONG),
            Ok(_) => return self.say_notice("There is no text on this computer's clipboard."),
            Err(e) => return self.say_notice(format!("The clipboard cannot be read: {e}.")),
        };
        match text.chars().count() {
            n if n > wire::remote::MAX_TYPED => self.say_notice(TOO_LONG),
            n if n > ASK_ABOVE => self.asking = Some(Asking::Type(text)),
            _ => self.tell(TypeText { text }),
        }
    }

    /// Something was copied on this computer.
    fn copied(&mut self, copied: input::clipboard::Copied) {
        use input::clipboard::Copied;
        let mut switches = self.switches.iter();
        let shared = switches.any(|s| s.switch() == Switch::ShareClipboard && s.on);
        match copied {
            Copied::Text(text) if shared && self.state == State::Joined => {
                let _ = self.say.send(Command::Copy(text));
            }
            Copied::TooLarge if shared => {
                self.say_notice("What was copied is larger than 1 MB, so it is not shared.");
            }
            Copied::Picture(png) if shared && self.may(Can::ClipboardPictures) => {
                let _ = self.say.send(Command::CopyPicture(png));
            }
            Copied::PictureTooLarge if shared => {
                self.say_notice(
                    "The picture you copied is larger than 20 MB, so it is not shared.",
                );
            }
            Copied::Failed(why) => {
                self.say_notice(format!("What was copied at the device is not here: {why}."));
            }
            _ => {}
        }
    }

    /// Whether what is done here is done there.
    fn acts(&self) -> bool {
        self.state == State::Joined && !self.suspended
    }

    /// Whoever sits here only watches from now on, or does something again.
    fn suspend(&mut self, on: bool) {
        self.suspended = on;
        self.tell(ReleaseAll {});
        for pane in &mut self.panes {
            pane.pressed.clear();
            pane.moved = false;
        }
        let _ = self.say.send(Command::Note(wire::remote::Happened {
            what: What::SuspendInput.into(),
            on: Some(on),
            ..wire::remote::Happened::default()
        }));
        self.redraw();
    }

    /// Why keys stay here, although there is a session.
    fn typing(&self) -> Option<Why> {
        Typing {
            question: self.asking.is_some() || !self.files.asked.is_empty(),
            folders: self.files.browser.is_some(),
            form: self.panes.iter().any(|p| p.form.is_some()),
            suspended: self.suspended,
            freed: self.keys_freed,
        }
        .why()
    }

    /// The keyboard is the device's while there is a picture to type at. This is
    /// asked after whatever has happened, and nowhere else.
    fn keys(&mut self) {
        let theirs = self.takes_keys();
        let mut kept = None;
        for pane in &self.panes {
            // Where keys come to windows, the system's own are only taken for
            // the one in front.
            let theirs = theirs && (!window::KEYS_COME_TO_WINDOWS || pane.window.has_focus());
            let Some(keyboard) = &pane.keyboard else {
                continue;
            };
            if keyboard.taken() != theirs {
                tracing::debug!(theirs, why = ?self.typing(), "whose the keys are");
                keyboard.take(theirs);
            }
            kept = kept.or(keyboard.kept().filter(|_| theirs));
        }
        if !theirs && self.held.leave() {
            self.tell(ReleaseAll {});
        }
        if let Some(why) = kept.filter(|_| !self.keeps_keys) {
            self.keeps_keys = true;
            self.say_notice(format!("{why} Essentials sends them."));
        }
    }

    /// Whether what is typed is the device's.
    fn takes_keys(&self) -> bool {
        self.state == State::Joined && self.typing().is_none()
    }

    /// A key came to a window as to any program's, where that is how all of
    /// them come. Whether it was the device's, and not for what is drawn here.
    fn typed(&mut self, event: &KeyEvent) -> bool {
        let down = event.state == ElementState::Pressed;
        if !window::KEYS_COME_TO_WINDOWS || down && !self.takes_keys() {
            return false;
        }
        let Some((code, extended)) = keys::code_of(event.physical_key) else {
            return false;
        };
        // What is written on it, whatever else is held.
        let is_q = matches!(
            event.key_without_modifiers(),
            Key::Character(c) if c.eq_ignore_ascii_case("q")
        );
        let letter = if is_q { window::Q } else { 0 };
        let Some(pressed) = self.held.key(code, extended, down, letter) else {
            return false;
        };
        self.key(pressed);
        true
    }

    /// What is said to somebody who points at the picture and would type in
    /// vain.
    fn hint(&self, pane: &Pane) -> Option<Why> {
        if self.state != State::Joined || !pane.is_over_picture() {
            return None;
        }
        let elsewhere = || (!pane.window.has_focus()).then_some(Why::Elsewhere);
        let deaf = || {
            let none = pane.keyboard.is_none() && !window::KEYS_COME_TO_WINDOWS;
            (pane.deaf || none).then_some(Why::Deaf)
        };
        self.typing().or_else(elsewhere).or_else(deaf)
    }

    /// A key has arrived in a window, as any program gets it. That is right for
    /// some, but if Windows has not asked our hook, it does not work any more,
    /// and there has to be another.
    fn heard_key(&mut self, i: usize) {
        let pane = &self.panes[i];
        if !pane.keyboard.as_ref().is_some_and(|k| k.is_deaf()) {
            return;
        }
        tracing::warn!("Windows does not ask for keys any more: it is told again to");
        self.panes[i].keyboard = None;
        let window = self.panes[i].window.clone();
        let keyboard = self.keyboard(&window);
        let pane = &mut self.panes[i];
        pane.keyboard = keyboard;
        pane.deaf = true;
        pane.redraw(Duration::ZERO);
    }

    /// The display somebody types at: the device gives keys to whatever has its
    /// focus, wherever that is.
    fn typed_at(&self) -> u32 {
        let pane = self
            .panes
            .iter()
            .find(|p| Some(p.window.id()) == self.focused)
            .or(self.panes.first());
        pane.and_then(|p| p.desk.displays.first())
            .map_or(0, |d| d.id)
    }

    /// Escape closes an open panel of the window it is pressed in, and is then not
    /// for the device: neither that it goes down nor that it comes up again.
    fn escapes(&mut self, code: u16, extended: bool, down: bool) -> bool {
        const ESCAPE: u16 = 1;
        if code != ESCAPE || extended {
            return false;
        }
        if !down {
            return std::mem::take(&mut self.escaping);
        }
        self.escaping |= self.closes_panel();
        self.escaping
    }

    /// Closes the panel that is open in the window with the keyboard, if any is.
    fn closes_panel(&mut self) -> bool {
        let focused = self.focused;
        let mut panes = self.panes.iter_mut();
        let pane = panes.find(|p| Some(p.window.id()) == focused && p.strip.open.is_some());
        let Some(pane) = pane else { return false };
        pane.strip.close();
        pane.redraw(Duration::ZERO);
        true
    }

    fn key(&mut self, pressed: window::Pressed) {
        for pane in &mut self.panes {
            pane.deaf = false;
        }
        match pressed {
            window::Pressed::Key {
                code,
                extended,
                down,
            } if self.escapes(code, extended, down) => {}
            window::Pressed::Key {
                code,
                extended,
                down,
            } => {
                let tag = self.tag();
                let display = self.typed_at();
                self.keys.sent(self.inputs);
                self.report.keys = Some(self.keys.text());
                tracing::debug!(down, tag = self.inputs, "a key is sent");
                self.tell(wire::remote::KeyChanged {
                    display,
                    scan_code: code.into(),
                    extended,
                    down,
                    tag,
                });
            }
            window::Pressed::Left => self.tell(ReleaseAll {}),
            window::Pressed::Freed => {
                self.tell(ReleaseAll {});
                self.keys_freed = true;
                self.say_notice(
                    "The keyboard is this computer's again. Click the picture to type there.",
                );
            }
        }
    }

    /// The pointer's place, if it has changed.
    fn moves(&mut self) {
        let acts = self.acts();
        for i in 0..self.panes.len() {
            let pane = &mut self.panes[i];
            if !std::mem::take(&mut pane.moved) || !acts {
                continue;
            }
            // Outside the picture it only goes on with a button held.
            if !pane.at_picture() && pane.pressed.is_empty() {
                continue;
            }
            let Some((display, x, y)) = pane.pixel() else {
                continue;
            };
            let tag = self.tag();
            self.tell(PointerMoved { display, x, y, tag });
        }
    }

    fn button(&mut self, i: usize, button: MouseButton, state: ElementState) {
        let button = match button {
            MouseButton::Left => Button::Left,
            MouseButton::Right => Button::Right,
            MouseButton::Middle => Button::Middle,
            MouseButton::Back => Button::Back,
            MouseButton::Forward => Button::Forward,
            MouseButton::Other(_) => return,
        };
        let down = state == ElementState::Pressed;
        let pane = &mut self.panes[i];
        let held = pane.pressed.contains(&button);
        if down {
            if self.state != State::Joined || !pane.at_picture() {
                tracing::debug!(over = pane.is_over_picture(), "a click is this computer's");
                return;
            }
            pane.strip.close();
            if self.suspended {
                self.redraw();
                return;
            }
            self.keys_freed = false;
            pane.pressed.push(button);
        } else if held {
            pane.pressed.retain(|b| *b != button);
        } else {
            return;
        }
        pane.moved = false;
        let Some((display, x, y)) = pane.pixel() else {
            return;
        };
        let tag = self.tag();
        self.tell(PointerButton {
            display,
            button: button.into(),
            down,
            x,
            y,
            tag,
        });
        self.redraw();
    }

    #[allow(clippy::cast_possible_truncation)]
    fn wheel(&mut self, i: usize, delta: MouseScrollDelta) {
        let pane = &self.panes[i];
        if !self.acts() || !pane.at_picture() {
            return;
        }
        let (x, y) = match delta {
            MouseScrollDelta::LineDelta(x, y) => (x * 120.0, y * 120.0),
            MouseScrollDelta::PixelDelta(p) => (p.x as f32, p.y as f32),
        };
        let Some((display, ..)) = pane.pixel() else {
            return;
        };
        let tag = self.tag();
        self.tell(PointerWheel {
            display,
            vertical: y.round() as i32,
            // The window counts to the left.
            horizontal: -x.round() as i32,
            tag,
        });
    }

    fn count(&mut self) {
        let now = Instant::now();
        if self.counted.is_some_and(|at| now - at < COUNT_EVERY) {
            return;
        }
        self.counted = Some(now);
        self.files.count();
        if let Some(used) = service::usage::now()
            && let Some((at, cpu)) = self.used.replace((now, used.cpu))
        {
            self.ours = Usage {
                cpu_percent: used.cpu.saturating_sub(cpu).as_secs_f32() / (now - at).as_secs_f32()
                    * 100.0,
                memory_bytes: used.memory,
            };
            tracing::debug!(
                memory = self.ours.memory_bytes >> 20,
                cpu = self.ours.cpu_percent,
                "this viewer"
            );
            self.report.viewer.push(self.ours);
        }
        let us = now_us();
        self.numbers.stages = self.stats.stages(us);
        self.numbers.input = self.stats.input(us);
        let (pictures, bits) = self.stats.rate(us);
        #[allow(clippy::cast_precision_loss)]
        let megabits = bits as f64 / 1e6;
        let mut lines = vec![
            (
                "Pictures",
                format!("{pictures} a second, {megabits:.2} Mbit/s"),
            ),
            ("Given up", format!("{} by the device", self.stats.dropped)),
        ];
        // In the order the device has them, not as they happen to be kept.
        let screens = self.displays.iter().filter_map(|d| self.screens.get(&d.id));
        let screens: Vec<&Screen> = screens.collect();
        let each = |what: &dyn Fn(&Screen) -> String| {
            let mut all: Vec<String> = screens.iter().map(|s| what(s)).collect();
            all.dedup();
            all.join(", ")
        };
        if !screens.is_empty() {
            lines.push((
                "Resolution",
                each(&|s| format!("{} × {}", s.stream.width, s.stream.height)),
            ));
            lines.push(("Capture", each(&|s| s.stream.capture.clone())));
            let codec = |s: &Screen| match s.stream.codec() {
                Codec::H264 => "H.264",
                Codec::Tiles => "Outpost Tiles",
                Codec::Plain => "Uncompressed",
                Codec::Unspecified => "Unknown",
            };
            lines.push(("Codec", each(&|s| codec(s).into())));
            lines.push((
                "Encoder",
                each(&|s| {
                    let kind = if s.stream.hardware {
                        "hardware"
                    } else {
                        "software"
                    };
                    format!("{} ({kind})", s.stream.encoder)
                }),
            ));
            lines.push(("Decoder", each(&|s| s.decoder.clone())));
        }
        if let Some(gpu) = &self.gpu {
            lines.push(("Drawn by", gpu.name.clone()));
        }
        let used = |u: Usage| {
            format!(
                "{:.0}% of a core, {} MB",
                u.cpu_percent,
                u.memory_bytes >> 20
            )
        };
        #[allow(clippy::cast_precision_loss)]
        let round = self.round_trip.map_or_else(
            || "Through the server".into(),
            |r| {
                format!(
                    "Through the server, {:.1} ms there and back",
                    r as f64 / 1e3
                )
            },
        );
        lines.push(("Path", round));
        lines.push(("Keys", self.keys.text()));
        if let Some(late) = self.hearing.as_ref().and_then(Hearing::delay_us) {
            self.report.sound.push(late);
            let text = format!("Heard {} ms after it is played", late / 1000);
            lines.push(("Sound", text));
        }
        lines.push(("Device", used(self.usage)));
        lines.push(("Viewer", used(self.ours)));
        self.numbers.lines = lines;
        self.facts = self.facts();
    }

    /// What the Information panel shows.
    fn facts(&self) -> Facts {
        let about = &self.about;
        let console = self.sessions.sessions.iter().find(|s| s.console);
        let at_console = match console {
            Some(s) if !s.user.is_empty() => s.user.clone(),
            Some(_) => "Nobody".into(),
            None => String::new(),
        };
        let lasted = self.joined.map_or(0, |at| at.elapsed().as_secs());
        let line = |name: &str| {
            let found = self.numbers.lines.iter().find(|(n, _)| *n == name);
            found.map(|(_, value)| value.clone()).unwrap_or_default()
        };
        Facts {
            device: vec![
                ("Friendly name", about.name.clone()),
                ("Name", about.host_name.clone()),
                ("Company", about.company.clone()),
                ("Site", about.site.clone()),
                ("Operating system", about.operating_system.clone()),
                ("At the console", at_console),
            ],
            session: vec![
                (
                    "Duration",
                    format!(
                        "{}:{:02}:{:02}",
                        lasted / 3600,
                        lasted / 60 % 60,
                        lasted % 60
                    ),
                ),
                ("Path", line("Path")),
                ("Codec", line("Codec")),
                ("Encoder", line("Encoder")),
                ("Line", line("Pictures")),
            ],
            has_page: about.page.is_some(),
        }
    }

    /// What is said in the middle of a window.
    fn message(&self, pane: &Pane) -> Option<Message> {
        let device = if self.device.is_empty() {
            "the device"
        } else {
            &self.device
        };
        let going_on = |title: String| Message {
            title,
            more: String::new(),
            busy: true,
            choices: &[],
        };
        Some(match &self.state {
            State::Joined => {
                match &self.asking {
                    Some(Asking::End) if pane.main => {
                        return Some(Message {
                            title: "End the session?".into(),
                            // This one is not among them while it is drawn.
                            more: format!("It has {} windows open.", self.panes.len() + 1),
                            busy: false,
                            choices: &["End Session", "Cancel"],
                        });
                    }
                    Some(Asking::Type(text)) if pane.main => {
                        return Some(Message {
                            title: format!("Type {} characters?", text.chars().count()),
                            more: format!("They go to whatever has the keyboard on {device}."),
                            busy: false,
                            choices: &["Type", "Cancel"],
                        });
                    }
                    Some(Asking::Restart(safe_mode)) if pane.main => {
                        let then = if *safe_mode {
                            "It starts in safe mode with networking, and normally again after that. "
                        } else {
                            ""
                        };
                        let before = match self.abilities.before_restart.as_str() {
                            "" => String::new(),
                            before => format!("{before} "),
                        };
                        return Some(Message {
                            title: format!("Restart {device}?"),
                            more: format!(
                                "{before}{then}Programs that are open there are closed, and what was not \
                                 saved in them is lost. The picture comes back by itself."
                            ),
                            busy: false,
                            choices: &["Restart", "Cancel"],
                        });
                    }
                    _ => {}
                }
                match &self.no_picture {
                    Some((reason, true)) => {
                        return Some(Message {
                            choices: if pane.main { &["Cancel"] } else { &[] },
                            ..going_on(reason.clone())
                        });
                    }
                    Some((reason, false)) => {
                        return Some(Message {
                            title: format!("Nothing is shown of {device}"),
                            more: sentence(reason),
                            busy: false,
                            choices: &[],
                        });
                    }
                    None => {}
                }
                let shown = &pane.desk.displays;
                if shown.is_empty() && !self.displays.is_empty() {
                    return Some(Message {
                        title: "Every monitor has its own window".into(),
                        more: "Put one back to see it here.".into(),
                        busy: false,
                        choices: &[],
                    });
                }
                if shown.iter().any(|d| self.latest.contains_key(&d.id)) {
                    return None;
                }
                going_on(format!("Waiting for {device}'s screen"))
            }
            State::Restarting => Message {
                more: format!("Waiting for {device} to come back: {}", self.waited()),
                ..going_on("Restarting…".into())
            },
            State::Connecting => going_on("Connecting".into()),
            State::WaitingForDevice => going_on(format!("Waiting for {device}")),
            State::Reconnecting(times) => Message {
                more: format!("The connection was lost. Attempt {times}."),
                ..going_on("Reconnecting".into())
            },
            State::UpdateOffered(version) if self.updating => Message {
                more: "The session opens when it is here.".into(),
                ..going_on(format!("Fetching version {version}"))
            },
            State::UpdateOffered(version) => {
                let by_hand = home::by_hand();
                let more = format!(
                    "The server has version {version}, and this is {}.",
                    release::VERSION
                );
                Message {
                    title: "There is a newer viewer".into(),
                    more: match by_hand {
                        Some(path) => format!(
                            "{more} It is one of this computer's packages: install the newer \
                             one from {}{path}.",
                            self.plan.options.server_url
                        ),
                        None => more,
                    },
                    busy: false,
                    choices: if by_hand.is_some() {
                        &["Download", "Not Now"]
                    } else {
                        &["Update", "Not Now"]
                    },
                }
            }
            State::Ended(reason) => Message {
                title: "The session has ended".into(),
                more: sentence(reason),
                busy: false,
                choices: &["Close"],
            },
        })
    }

    /// How long the device has been restarting.
    fn waited(&self) -> String {
        let seconds = self.restarting.map_or(0, |at| at.elapsed().as_secs());
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }

    fn choose(&mut self, choice: usize, event_loop: &ActiveEventLoop) {
        match (&self.state, choice) {
            (State::UpdateOffered(_), 0) => {
                if let Some(path) = home::by_hand() {
                    let page = format!("{}{path}", self.plan.options.server_url);
                    if let Err(e) = window::open_address(&page) {
                        self.say_notice(format!("The browser does not open: {e}."));
                    }
                    // This session goes on with the one there is.
                    let _ = self.say.send(Command::NotNow);
                    return self.redraw();
                }
                self.updating = true;
                let (server, proxy) = (self.plan.options.server_url.clone(), self.proxy.clone());
                std::thread::spawn(move || {
                    let _ = proxy.send_event(Happened::Updated(home::update(&server)));
                });
            }
            (State::UpdateOffered(_), _) => {
                let _ = self.say.send(Command::NotNow);
            }
            (State::Ended(_), _) => event_loop.exit(),
            (State::Joined, _) => match self.asking.take() {
                None if self.no_picture.as_ref().is_some_and(|(_, asked)| *asked) => {
                    event_loop.exit();
                }
                Some(Asking::End) if choice == 0 => event_loop.exit(),
                Some(Asking::Type(text)) if choice == 0 => self.tell(TypeText { text }),
                Some(Asking::Restart(safe_mode)) if choice == 0 => {
                    let _ = self.say.send(Command::Restart(safe_mode));
                }
                _ => {}
            },
            _ => {}
        }
        self.redraw();
    }

    fn draw(&mut self, i: usize, event_loop: &ActiveEventLoop) {
        self.count();
        let old = self.notice.as_ref();
        if old.is_some_and(|(_, at)| at.elapsed() > NOTICE) {
            self.notice = None;
        }
        // Out of the list while it is drawn: it is shown what all of them have
        // in common.
        let mut pane = self.panes.remove(i);
        let message = self.message(&pane);
        let hint = self.hint(&pane);
        let drawn = pane.draw(&self.scene(message.as_ref(), hint));
        let (id, main, choosing) = (pane.window.id(), pane.main, pane.is_choosing());
        self.panes.insert(i, pane);
        if main && choosing != self.wanted.previews {
            self.ask(StartStream {
                previews: choosing,
                ..self.wanted.clone()
            });
        }
        for shown in &drawn.shown {
            self.shown(shown);
        }
        if let Some(choice) = drawn.chosen {
            self.choose(choice, event_loop);
        }
        if let Some(wish) = drawn.wish {
            self.wish(wish, id, event_loop);
        }
    }

    fn wish(&mut self, wish: Wish, from: WindowId, event_loop: &ActiveEventLoop) {
        match wish {
            Wish::Files(wish) => {
                for next in self.files.wish(wish) {
                    self.next(next);
                }
                self.redraw();
            }
            Wish::Credentials(wish) => self.credentials(wish),
            Wish::Shot(wish) => self.shot(wish),
            Wish::Sound(wish) => self.sound(wish),
            Wish::Share(wish) => self.share(wish),
            Wish::Print(wish) => self.print(wish),
            Wish::OpenPage => self.open_page(),
            Wish::SecureAttention => self.tell(SecureAttention {}),
            Wish::LockScreen => self.tell(LockScreen {}),
            Wish::Restart(safe_mode) => {
                self.asking = Some(Asking::Restart(safe_mode));
                self.redraw();
            }
            Wish::Press(chord) => {
                let press = |down| {
                    move |(code, extended): &(u16, bool)| window::Pressed::Key {
                        code: *code,
                        extended: *extended,
                        down,
                    }
                };
                let down = chord.iter().map(press(true));
                for pressed in down.chain(chord.iter().rev().map(press(false))) {
                    self.key(pressed);
                }
            }
            Wish::TypeClipboard => self.type_clipboard(),
            Wish::Suspend(on) => self.suspend(on),
            Wish::Switch(switch, on) => self.tell(SetSwitch {
                switch: switch.into(),
                on,
            }),
            Wish::Show(Shows::One(id)) if self.choice.popped.contains(&id) => {
                let own = self
                    .panes
                    .iter()
                    .find(|p| !p.main && p.shows == Shows::One(id));
                if let Some(pane) = own {
                    pane.window.set_minimized(false);
                    pane.window.focus_window();
                }
            }
            Wish::Show(shows) => {
                self.choice.shows = shows;
                self.show_in_main();
            }
            Wish::Quality(quality) => self.ask(StartStream {
                quality: quality.into(),
                ..self.wanted.clone()
            }),
            Wish::LogonSession(session) => self.ask(StartStream {
                windows_session: session,
                ..self.wanted.clone()
            }),
            Wish::PopOut(id) => self.pop_out(id, None, event_loop),
            Wish::PutBack => self.close(from, event_loop),
        }
    }

    /// Closes a window: a monitor's own, or the session with the first one.
    fn close(&mut self, id: WindowId, event_loop: &ActiveEventLoop) {
        let Some(pane) = self.panes.iter().find(|p| p.window.id() == id) else {
            return;
        };
        match pane.shows {
            Shows::One(display) if !pane.main => self.put_back(display),
            _ if self.panes.len() > 1 && self.state == State::Joined => {
                self.asking = Some(Asking::End);
                self.redraw();
            }
            _ => event_loop.exit(),
        }
    }

    /// As if somebody had dropped a file onto the middle of the first window.
    fn drop_for_a_test(&mut self) {
        let can = self.state == State::Joined && self.greeted;
        if !can || self.plan.drop.is_none() {
            return;
        }
        if let (Some(file), Some(main)) = (self.plan.drop.take(), self.panes.first()) {
            let at = main.placed.at;
            let middle = (at.x + at.width / 2.0, at.y + at.height / 2.0);
            self.dropped_at = Some((main.window.id(), middle));
            self.dropped.push(file);
        }
    }

    fn shown(&mut self, shown: &Shown) {
        self.drop_for_a_test();
        self.stats.add(shown);
        let report = &mut self.report;
        if report.pictures == 0 {
            report.first_us = shown.at[6] - self.began;
        }
        report.lasted_us = shown.at[6] - self.began - report.first_us;
        report.pictures += 1;
        report.bytes += shown.bytes as u64;
        report.dropped = shown.dropped;
        report.summary.add(shown);
        if let Some(record) = &mut self.plan.record
            && let Err(e) = record.add(shown)
        {
            self.plan.record = None;
            self.say_notice(format!("The record is not written any more: {e}."));
        }
    }

    /// Leaves the session to another viewer, with its ticket.
    pub fn forget(&mut self) {
        self.panes.clear();
    }

    /// Ends the session, and waits until the server knows.
    pub fn finish(&mut self) {
        self.remember();
        let _ = self.say.send(Command::End("the viewer was closed".into()));
        self.panes.clear();
        if let Some(connection) = self.connection.take() {
            let until = Instant::now() + GOODBYE;
            while !connection.is_finished() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        if let Some(record) = self.plan.record.take()
            && let Err(e) = record.finish()
        {
            self.report.notices.push(format!("the record: {e}"));
        }
    }
}

impl ApplicationHandler<Happened> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if !self.panes.is_empty() {
            return;
        }
        self.display = Some(event_loop.owned_display_handle());
        match self.open(event_loop, Shows::All, None) {
            Ok(()) => self.connect(),
            Err(e) => {
                self.trouble = Some(e);
                event_loop.exit();
            }
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, happened: Happened) {
        match happened {
            Happened::Session(event) => self.session(event, event_loop),
            Happened::Made(made) => self.made(made),
            Happened::Key(pressed) => self.key(pressed),
            Happened::Copied(copied) => self.copied(copied),
            Happened::Fell(dropped) => {
                let is = |p: &&mut Pane| window::handle(&*p.window) == Some(dropped.window);
                if let Some(pane) = self.panes.iter_mut().find(is) {
                    let scale = pane.window.scale_factor();
                    #[allow(clippy::cast_possible_truncation)]
                    let at = ((dropped.x * scale) as f32, (dropped.y * scale) as f32);
                    pane.pointer = at;
                    self.dropped_at = Some((pane.window.id(), at));
                }
                self.fall(dropped.files);
            }
            Happened::Picked(sources) => self.send(sources),
            Happened::Placed(sources, folder) => {
                self.next(Next::Do(client::Files::Receive(sources, folder)));
            }
            Happened::ShotsInto(folder, at_once) => {
                choice::keep_shots_folder(&folder);
                self.shots.folder = Some(folder.clone());
                if at_once {
                    self.take_shot(To::Folder(folder));
                }
                self.redraw();
            }
            Happened::Offers(Ok(offers)) => {
                self.sharing.offers = offers;
                self.redraw();
            }
            Happened::Offers(Err(e)) => {
                self.say_notice(format!("Your screen cannot be shared: {}", sentence(&e)));
            }
            Happened::Shared(shared) => {
                self.left_out = shared;
                self.leave_out();
            }
            Happened::NoSound(reason) => {
                self.say_notice(format!("The device is not heard: {}", sentence(&reason)));
                self.sound(SoundWish::Hear(false));
            }
            Happened::Printed(number, done) => {
                if let Some(print) = self.prints.find(number) {
                    print.busy = false;
                }
                match done {
                    Ok(true) => self.say_notice("It is with your printer."),
                    Ok(false) => self.redraw(),
                    Err(e) => self.say_notice(format!("It was not printed: {}", sentence(&e))),
                }
            }
            Happened::PrintSaved(Err(e)) => {
                self.say_notice(format!("It was not saved: {}", sentence(&e)));
            }
            Happened::PrintSaved(Ok(path)) | Happened::Saved(Ok(path)) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                self.say_notice(format!("Saved as {name}."));
            }
            Happened::Saved(Err(e)) => {
                self.say_notice(format!("The screenshot was not saved: {}", sentence(&e)));
            }
            Happened::Updated(Ok(())) => {
                self.start_again = true;
                event_loop.exit();
            }
            Happened::Updated(Err(reason)) => {
                self.updating = false;
                self.say_notice(format!(
                    "The newer viewer was not installed: {}",
                    sentence(&reason)
                ));
            }
        }
    }

    #[allow(clippy::cast_possible_truncation)]
    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(i) = self.panes.iter().position(|p| p.window.id() == id) else {
            return;
        };
        if let WindowEvent::RedrawRequested = event {
            return self.draw(i, event_loop);
        }
        if let WindowEvent::KeyboardInput {
            event,
            is_synthetic: false,
            ..
        } = &event
            && self.typed(event)
        {
            return;
        }
        let pane = &mut self.panes[i];
        let heard = pane.input.on_window_event(&pane.window, &event);
        if heard.repaint {
            pane.redraw(Duration::ZERO);
        }
        match event {
            WindowEvent::CloseRequested => self.close(id, event_loop),
            WindowEvent::CursorMoved {
                position: PhysicalPosition { x, y },
                ..
            } => {
                pane.pointer = (x as f32, y as f32);
                pane.pointed = true;
                pane.moved = true;
            }
            WindowEvent::CursorLeft { .. } => pane.pointed = false,
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } if event.state == ElementState::Pressed => {
                // While keys stay here they come this way.
                if event.logical_key == Key::Named(NamedKey::Escape) {
                    self.closes_panel();
                }
                self.heard_key(i);
            }
            WindowEvent::MouseInput { state, button, .. } => {
                // On its way there the pointer was here.
                self.moves();
                self.button(i, button, state);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                self.moves();
                self.wheel(i, delta);
            }
            WindowEvent::DroppedFile(path) => {
                // While something is dragged no movement is told.
                if let Some((x, y)) = window::handle(&*pane.window).and_then(window::pointer_in) {
                    pane.pointer = (x as f32, y as f32);
                }
                self.dropped_at = Some((id, pane.pointer));
                self.dropped.push(path);
            }
            WindowEvent::Focused(true) => self.focused = Some(id),
            WindowEvent::Focused(false) => {
                pane.pressed.clear();
                self.held.leave();
                self.tell(ReleaseAll {});
            }
            _ => {}
        }
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        // They use what the windows are on.
        self.clipboard = None;
        for pane in &mut self.panes {
            pane.keyboard = None;
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.moves();
        self.keys();
        // The system tells of them one after the other.
        if !self.dropped.is_empty() {
            let dropped = std::mem::take(&mut self.dropped);
            self.fall(dropped);
        }
        let now = Instant::now();
        while let Some(i) = self.falling.iter().position(|f| f.until <= now) {
            tracing::debug!("the device does not say in time what files fell onto");
            let sources = self.falling.remove(i).sources;
            self.send(sources);
        }
        if self.plan.until.is_some_and(|at| at <= Instant::now()) {
            return event_loop.exit();
        }
        let falls = self.falling.iter().map(|f| f.until);
        let mut next = self.plan.until.into_iter().chain(falls).min();
        for pane in &mut self.panes {
            if pane.draw_again.is_some_and(|at| at <= Instant::now()) {
                pane.draw_again = None;
                pane.window.request_redraw();
            }
            next = next.into_iter().chain(pane.draw_again).min();
        }
        event_loop.set_control_flow(next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }
}

/// The smallest pattern that can carry its number.
pub const NARROWEST: u32 = pattern::NARROWEST;
