// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A session and its windows.
//!
//! The window's thread draws and hears people; the session's connection and
//! the decoder have threads of their own, and tell it with [`Happened`].

use std::{
    collections::VecDeque,
    fs::File,
    io::BufWriter,
    sync::{Arc, mpsc::Sender},
    thread::JoinHandle,
    time::{Duration, Instant},
};

use capture::pattern;
use client::{
    Arrived, Command, Event, Options, State,
    headless::Report,
    stats::{Record, Shown, Stats},
};
use egui::{Color32, Rect, TextureHandle, ViewportId, pos2};
use session::timing::now_us;
use tokio::sync::mpsc::UnboundedSender;
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalSize, PhysicalPosition},
    event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy},
    window::{Fullscreen, Window, WindowId},
};
use wire::remote::{
    CursorMoved, CursorShape, InputTag, KeyChanged, KeyFrameWanted, PointerButton, PointerMoved,
    PointerWheel, ReleaseAll, SecureAttention, StreamStarted, Usage, ViewerMessage,
    pointer_button::Button,
};

use crate::{
    decode::{self, Decoded, Made, Work},
    draw::Canvas,
    home,
    place::{Area, Placed, place},
    ui::{
        overlay::{self, Numbers},
        parts::{STRIP, Strip},
        theme,
        toolbar::{self, View, Wish},
    },
};

/// How long a notice stays.
const NOTICE: Duration = Duration::from_secs(6);
/// How near the top edge the pointer brings the toolbar back, in points.
const EDGE: f32 = 4.0;
/// Nothing but a new picture is drawn sooner after the last time than this.
/// The display does not hold drawing up, so something else has to.
pub const PACE: Duration = Duration::from_millis(8);
/// How long the session gets to say goodbye when the window is closed.
const GOODBYE: Duration = Duration::from_secs(3);
/// The Statistics overlay is kept up to date this often.
const COUNT_EVERY: Duration = Duration::from_millis(500);

/// What the other threads tell the windows'.
pub enum Happened {
    Session(Event),
    Made(Made),
    #[cfg(windows)]
    Key(window::Pressed),
    /// Fetching the newer viewer came to this.
    Updated(Result<(), String>),
}

/// How a session is taken part in.
pub struct Plan {
    pub options: Options,
    pub record: Option<Record<BufWriter<File>>>,
    /// Opens with the Statistics overlay.
    pub statistics: bool,
    /// When it is to close by itself, for measuring.
    pub until: Option<Instant>,
    /// Starts the viewer again after an update, with the same arguments.
    pub link: Vec<String>,
}

/// One display of the device in a window of its own.
struct Pane {
    /// Which one: known when its pictures begin.
    display: u32,
    window: Arc<Window>,
    canvas: Canvas,
    context: egui::Context,
    input: egui_winit::State,
    works: Sender<Work>,
    #[cfg(windows)]
    keyboard: Option<window::Keyboard>,
    /// Somebody gave the keyboard back to this computer.
    keys_freed: bool,
    strip: Strip,
    view: View,
    full_screen: bool,
    stream: Option<StreamStarted>,
    decoder: String,
    placed: Placed,
    pointer: (f32, f32),
    /// The pointer was moved, which the device is yet to be told.
    moved: bool,
    /// The interface has the pointer, not the picture.
    over_interface: bool,
    /// Buttons that are held on the device.
    pressed: Vec<Button>,
    /// The device's cursor.
    cursor: Option<(TextureHandle, CursorShape)>,
    cursor_at: CursorMoved,
    /// The picture that was taken and is yet to be drawn.
    fresh: Option<Shown>,
    draw_again: Option<Instant>,
    drawn: Option<Instant>,
}

pub struct App {
    plan: Plan,
    proxy: EventLoopProxy<Happened>,
    say: UnboundedSender<Command>,
    connection: Option<JoinHandle<()>>,
    commands: Option<tokio::sync::mpsc::UnboundedReceiver<Command>>,
    /// Several windows may show one session, each a display. Now it is one.
    panes: Vec<Pane>,
    state: State,
    /// A newer viewer is being fetched.
    updating: bool,
    device: String,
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
            plan,
            proxy,
            say,
            connection: None,
            commands: Some(commands),
            panes: Vec::new(),
            state: State::Connecting,
            updating: false,
            device: String::new(),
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

    fn open(&mut self, event_loop: &ActiveEventLoop) -> Result<(), String> {
        let attributes = Window::default_attributes()
            .with_title("Outpost")
            .with_window_icon(home::icon())
            .with_inner_size(LogicalSize::new(1280.0, 760.0))
            .with_min_inner_size(LogicalSize::new(480.0, 320.0));
        let window = event_loop
            .create_window(attributes)
            .map(Arc::new)
            .map_err(|e| format!("There is no window: {e}."))?;
        let (canvas, bench) = Canvas::new(window.clone())?;
        let context = egui::Context::default();
        theme::apply(&context)?;
        let input =
            egui_winit::State::new(context.clone(), ViewportId::ROOT, &window, None, None, None);
        let proxy = self.proxy.clone();
        let works = decode::start(bench, move |made| {
            let _ = proxy.send_event(Happened::Made(made));
        });
        #[cfg(windows)]
        let keyboard = self.keyboard(&window);
        self.panes.push(Pane {
            display: 0,
            window,
            canvas,
            context,
            input,
            works,
            #[cfg(windows)]
            keyboard,
            keys_freed: false,
            strip: Strip::default(),
            view: View {
                statistics: self.plan.statistics,
                ..View::default()
            },
            full_screen: false,
            stream: None,
            decoder: String::new(),
            placed: Placed::default(),
            pointer: (0.0, 0.0),
            moved: false,
            over_interface: false,
            pressed: Vec::new(),
            cursor: None,
            cursor_at: CursorMoved::default(),
            fresh: None,
            draw_again: Some(Instant::now()),
            drawn: None,
        });
        Ok(())
    }

    #[cfg(windows)]
    fn keyboard(&mut self, window: &Window) -> Option<window::Keyboard> {
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let handle = match window.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(handle) => handle.hwnd.get(),
            _ => return None,
        };
        let proxy = self.proxy.clone();
        let keyboard = window::Keyboard::new(handle, move |pressed| {
            let _ = proxy.send_event(Happened::Key(pressed));
        });
        keyboard
            .inspect_err(|e| self.notice = Some((format!("{e}."), Instant::now())))
            .ok()
    }

    /// Begins the session, once there is a window to show it in.
    fn connect(&mut self) {
        let Some(commands) = self.commands.take() else {
            return;
        };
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

    fn session(&mut self, event: Event) {
        match event {
            Event::State(state) => {
                tracing::info!(?state, "the session");
                match &state {
                    State::Joined if self.state != State::Joined => {
                        if self.report.pictures == 0 && cfg!(windows) {
                            self.say_notice("Ctrl+Alt+Shift+Q gives the keyboard back.");
                        }
                    }
                    State::Ended(reason) => self.report.ended.clone_from(reason),
                    _ => {}
                }
                self.state = state;
                // Whatever is held there was let go of by the device.
                for pane in &mut self.panes {
                    pane.pressed.clear();
                }
                self.keys();
            }
            Event::Device(name) => {
                for pane in &self.panes {
                    pane.window.set_title(&format!("{name} – Outpost"));
                }
                self.device = name;
            }
            // R0 has one window, for the primary display.
            Event::Displays(_) => {}
            Event::Stream(stream) => {
                self.report.stream = Some(stream.clone());
                if let Some(pane) = self.panes.first_mut() {
                    pane.display = stream.display;
                    pane.canvas.forget();
                    pane.fresh = None;
                    pane.stream = Some(stream.clone());
                    let _ = pane.works.send(Work::Stream(stream));
                }
            }
            Event::Picture(arrived) => return self.arrived(arrived),
            Event::CursorShape(shape) => {
                if let Some(pane) = self.pane_of(shape.display) {
                    pane.shape(shape);
                }
            }
            Event::CursorMoved(at) => {
                if let Some(pane) = self.pane_of(at.display) {
                    pane.cursor_at = at;
                }
            }
            Event::InputDone(number, at) => {
                while let Some((n, made)) = self.waiting.pop_front_if(|(n, _)| *n <= number) {
                    if let Some(at) = at.filter(|_| n == number) {
                        self.stats.input_done(now_us(), (at - made).max(0));
                        self.report.input.push((at - made).max(0));
                    }
                }
                return;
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

    fn pane_of(&mut self, display: u32) -> Option<&mut Pane> {
        self.panes.iter_mut().find(|p| p.display == display)
    }

    fn arrived(&mut self, arrived: Arrived) {
        if let Some(pane) = self.pane_of(arrived.frame.display) {
            let _ = pane.works.send(Work::Picture(arrived));
        }
    }

    fn made(&mut self, made: Made) {
        match made {
            Made::Decoder { name, hardware } => {
                let kind = if hardware { "hardware" } else { "software" };
                let decoder = format!("{name} ({kind})");
                self.report.decoder.clone_from(&decoder);
                if let Some(pane) = self.panes.first_mut() {
                    pane.decoder = decoder;
                }
            }
            Made::Picture(decoded) => {
                let Some(pane) = self.pane_of(decoded.display) else {
                    return;
                };
                if let Err(e) = pane.take(&decoded) {
                    self.say_notice(format!("The picture cannot be shown: {e}."));
                }
            }
            Made::KeyFrameWanted(display) => self.tell(KeyFrameWanted { display }),
            Made::Failed(reason) => self.say_notice(reason),
        }
    }

    /// The keyboard is the device's while there is a picture to type at.
    fn keys(&self) {
        #[cfg(windows)]
        for pane in &self.panes {
            if let Some(keyboard) = &pane.keyboard {
                keyboard.take(self.state == State::Joined && !pane.keys_freed);
            }
        }
    }

    #[cfg(windows)]
    fn key(&mut self, pressed: window::Pressed) {
        match pressed {
            window::Pressed::Key {
                code,
                extended,
                down,
            } => {
                let tag = self.tag();
                let display = self.panes.first().map_or(0, |p| p.display);
                self.tell(KeyChanged {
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
                for pane in &mut self.panes {
                    pane.keys_freed = true;
                }
                self.say_notice(
                    "The keyboard is this computer's again. Click the picture to type there.",
                );
            }
        }
    }

    /// The pointer's place, if it has changed.
    fn moves(&mut self) {
        for i in 0..self.panes.len() {
            let pane = &mut self.panes[i];
            if !std::mem::take(&mut pane.moved) || self.state != State::Joined {
                continue;
            }
            // Outside the picture it only goes on with a button held.
            let inside = pane.placed.has(pane.pointer) && !pane.over_interface;
            if pane.stream.is_none() || !(inside || !pane.pressed.is_empty()) {
                continue;
            }
            let ((x, y), display) = (pane.placed.pixel(pane.pointer), pane.display);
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
            if self.state != State::Joined
                || pane.stream.is_none()
                || pane.over_interface
                || !pane.placed.has(pane.pointer)
            {
                return;
            }
            pane.strip.open = None;
            pane.keys_freed = false;
            pane.pressed.push(button);
        } else if held {
            pane.pressed.retain(|b| *b != button);
        } else {
            return;
        }
        let ((x, y), display) = (pane.placed.pixel(pane.pointer), pane.display);
        pane.moved = false;
        self.keys();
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
        if self.state != State::Joined || pane.over_interface || !pane.placed.has(pane.pointer) {
            return;
        }
        let (x, y) = match delta {
            MouseScrollDelta::LineDelta(x, y) => (x * 120.0, y * 120.0),
            MouseScrollDelta::PixelDelta(p) => (p.x as f32, p.y as f32),
        };
        let display = pane.display;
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
        if let Some(pane) = self.panes.first() {
            if let Some(s) = &pane.stream {
                let kind = if s.hardware { "hardware" } else { "software" };
                lines.push(("Resolution", format!("{} × {}", s.width, s.height)));
                lines.push(("Capture", s.capture.clone()));
                lines.push(("Encoder", format!("{} ({kind})", s.encoder)));
            }
            lines.push(("Decoder", pane.decoder.clone()));
            lines.push(("Drawn by", pane.canvas.adapter.clone()));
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
        lines.push(("Device", used(self.usage)));
        lines.push(("Viewer", used(self.ours)));
        self.numbers.lines = lines;
    }

    /// What is said in the middle of the window: a title, more about it,
    /// whether something goes on, and what can be done.
    fn message(&self) -> Option<(String, String, bool, &'static [&'static str])> {
        let device = if self.device.is_empty() {
            "the device"
        } else {
            &self.device
        };
        let more = String::new();
        Some(match &self.state {
            State::Joined => {
                if self.panes.iter().any(|p| p.canvas.picture_id().is_some()) {
                    return None;
                }
                (format!("Waiting for {device}'s screen"), more, true, &[])
            }
            State::Connecting => ("Connecting".into(), more, true, &[]),
            State::WaitingForDevice => (format!("Waiting for {device}"), more, true, &[]),
            State::Reconnecting(times) => (
                "Reconnecting".into(),
                format!("The connection was lost. Attempt {times}."),
                true,
                &[],
            ),
            State::UpdateOffered(version) if self.updating => (
                format!("Fetching version {version}"),
                "The session opens when it is here.".into(),
                true,
                &[],
            ),
            State::UpdateOffered(version) => (
                "There is a newer viewer".into(),
                format!(
                    "The server has version {version}, and this is {}.",
                    release::VERSION
                ),
                false,
                &["Update", "Not Now"],
            ),
            State::Ended(reason) => (
                "The session has ended".into(),
                sentence(reason),
                false,
                &["Close"],
            ),
        })
    }

    fn choose(&mut self, choice: usize, event_loop: &ActiveEventLoop) {
        match (&self.state, choice) {
            (State::UpdateOffered(_), 0) => {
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
            _ => {}
        }
        self.redraw();
    }

    fn draw(&mut self, i: usize, event_loop: &ActiveEventLoop) {
        self.count();
        let message = self.message();
        if self
            .notice
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() > NOTICE)
        {
            self.notice = None;
        }
        let notice = self.notice.as_ref().map(|(text, _)| text.as_str());
        let joined = self.state == State::Joined;
        let (chosen, wish, shown) =
            self.panes[i].draw(joined, message.as_ref(), notice, &self.numbers);
        if let Some(shown) = shown {
            self.shown(&shown);
        }
        if wish == Some(Wish::SecureAttention) {
            self.tell(SecureAttention {});
        }
        if let Some(choice) = chosen {
            self.choose(choice, event_loop);
        }
    }

    fn shown(&mut self, shown: &Shown) {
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

/// A reason as a sentence.
fn sentence(reason: &str) -> String {
    let mut letters = reason.chars();
    let Some(first) = letters.next() else {
        return String::new();
    };
    let text: String = first.to_uppercase().chain(letters).collect();
    if text.ends_with('.') {
        text
    } else {
        text + "."
    }
}

impl Pane {
    /// Has the window drawn after `delay`, or sooner if that was asked for.
    fn redraw(&mut self, delay: Duration) {
        let Some(at) = Instant::now().checked_add(delay) else {
            return;
        };
        let at = self.drawn.map_or(at, |drawn| at.max(drawn + PACE));
        self.draw_again = Some(self.draw_again.map_or(at, |before| before.min(at)));
    }

    fn take(&mut self, decoded: &Decoded) -> Result<(), String> {
        self.canvas.picture(decoded)?;
        self.fresh = Some(decoded.way.clone());
        self.window.request_redraw();
        Ok(())
    }

    fn shape(&mut self, shape: CursorShape) {
        let size = [shape.width as usize, shape.height as usize];
        if size[0] * size[1] * 4 != shape.rgba.len() || shape.rgba.is_empty() {
            return;
        }
        let image = egui::ColorImage::from_rgba_unmultiplied(size, &shape.rgba);
        let texture = self
            .context
            .load_texture("cursor", image, egui::TextureOptions::LINEAR);
        self.cursor = Some((texture, shape));
    }

    #[allow(clippy::type_complexity)]
    fn draw(
        &mut self,
        joined: bool,
        message: Option<&(String, String, bool, &'static [&'static str])>,
        notice: Option<&str>,
        numbers: &Numbers,
    ) -> (Option<usize>, Option<Wish>, Option<Shown>) {
        let input = self.input.take_egui_input(&self.window);
        let context = self.context.clone();
        let scale = egui_winit::pixels_per_point(&context, &self.window);
        let size = self.window.inner_size();
        self.canvas.resize(size.width, size.height);
        let (mut chosen, mut wish) = (None, None);
        let strip = if self.full_screen { 0.0 } else { STRIP };
        #[allow(clippy::cast_precision_loss)]
        let (width, height) = (size.width as f32, size.height as f32);
        let top = (strip * scale).round();
        let room = Area {
            x: 0.0,
            y: top,
            width,
            height: (height - top).max(1.0),
        };
        if let Some(stream) = &self.stream {
            self.placed = place(
                (stream.width, stream.height),
                room,
                self.view.zoom,
                self.pointer,
            );
        }
        let output = context.run_ui(input, |ui| {
            let context = ui.ctx().clone();
            let painter = ui.painter().clone();
            let all = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(width, height) / scale);
            painter.rect_filled(all, 0.0, theme::AROUND);
            if let Some(id) = self.canvas.picture_id() {
                self.picture(&painter.with_clip_rect(all), id, scale, joined);
            }
            if strip > 0.0 {
                let bar = Rect::from_min_size(all.min, egui::vec2(all.width(), strip));
                painter.rect_filled(bar, 0.0, theme::PAGE);
            }
            if self.view.statistics {
                overlay::statistics(&context, numbers, strip);
            }
            let wanted = !self.full_screen
                || self.strip.open.is_some()
                || self.pointer.1 / scale < EDGE
                || (self.over_interface && self.pointer.1 / scale < STRIP + EDGE);
            if wanted {
                (_, wish) =
                    toolbar::show(&context, &mut self.strip, &mut self.view, self.placed.scale);
            }
            if let Some((title, more, busy, choices)) = message {
                if self.canvas.picture_id().is_some() {
                    let dim = Color32::from_black_alpha(150);
                    painter.rect_filled(all, 0.0, dim);
                }
                chosen = overlay::state(&context, title, more, *busy, choices);
            }
            if let Some(text) = notice {
                overlay::notice(&context, text);
                context.request_repaint_after(Duration::from_millis(500));
            }
            if self.view.statistics {
                context.request_repaint_after(COUNT_EVERY);
            }
        });
        self.over_interface =
            context.is_pointer_over_egui() || (message.is_some() && !joined) || self.in_bar(top);
        self.input
            .handle_platform_output(&self.window, output.platform_output);
        // The device's own cursor is there instead.
        let hidden = joined
            && self.cursor.is_some()
            && !self.over_interface
            && self.placed.has(self.pointer);
        self.window.set_cursor_visible(!hidden);
        if self.view.full_screen != self.full_screen {
            self.full_screen = self.view.full_screen;
            let full = self.full_screen.then_some(Fullscreen::Borderless(None));
            self.window.set_fullscreen(full);
        }
        let delay = output
            .viewport_output
            .values()
            .map(|v| v.repaint_delay)
            .min()
            .unwrap_or(Duration::MAX);
        self.draw_again = None;
        self.drawn = Some(Instant::now());
        self.redraw(delay);
        let jobs = context.tessellate(output.shapes, output.pixels_per_point);
        let drawn = self
            .canvas
            .draw(&jobs, output.textures_delta, output.pixels_per_point);
        let shown = self.fresh.take_if(|_| drawn).map(|mut shown| {
            shown.at[6] = now_us();
            shown
        });
        (chosen, wish, shown)
    }

    fn in_bar(&self, top: f32) -> bool {
        self.pointer.1 < top
    }

    fn picture(&self, painter: &egui::Painter, id: egui::TextureId, scale: f32, joined: bool) {
        let point = |x: f32, y: f32| pos2(x / scale, y / scale);
        let at = self.placed.at;
        let rect = Rect::from_min_max(point(at.x, at.y), point(at.x + at.width, at.y + at.height));
        let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        painter.image(id, rect, whole, Color32::WHITE);
        let Some((texture, shape)) = self.cursor.as_ref().filter(|_| joined) else {
            return;
        };
        if !self.cursor_at.visible {
            return;
        }
        #[allow(clippy::cast_precision_loss)]
        {
            let (x, y) = self.placed.point((self.cursor_at.x, self.cursor_at.y));
            let size = self.placed.scale;
            let (x, y) = (
                (x - shape.hot_x as f32 * size).round(),
                (y - shape.hot_y as f32 * size).round(),
            );
            let (w, h) = (shape.width as f32 * size, shape.height as f32 * size);
            let rect = Rect::from_min_max(point(x, y), point(x + w, y + h));
            painter
                .with_clip_rect(Rect::from_min_max(
                    point(at.x, at.y),
                    point(at.x + at.width, at.y + at.height),
                ))
                .image(texture.id(), rect, whole, Color32::WHITE);
        }
    }
}

impl ApplicationHandler<Happened> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if !self.panes.is_empty() {
            return;
        }
        match self.open(event_loop) {
            Ok(()) => self.connect(),
            Err(e) => {
                self.trouble = Some(e);
                event_loop.exit();
            }
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, happened: Happened) {
        match happened {
            Happened::Session(event) => self.session(event),
            Happened::Made(made) => self.made(made),
            #[cfg(windows)]
            Happened::Key(pressed) => self.key(pressed),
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
        let pane = &mut self.panes[i];
        let heard = pane.input.on_window_event(&pane.window, &event);
        if heard.repaint {
            pane.redraw(Duration::ZERO);
        }
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::CursorMoved {
                position: PhysicalPosition { x, y },
                ..
            } => {
                pane.pointer = (x as f32, y as f32);
                pane.moved = true;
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
            WindowEvent::Focused(false) => {
                pane.pressed.clear();
                self.tell(ReleaseAll {});
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.moves();
        if self.plan.until.is_some_and(|at| at <= Instant::now()) {
            return event_loop.exit();
        }
        let mut next = self.plan.until;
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
