// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! One window: the displays it shows, and the interface over them.

use std::{
    collections::HashMap,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use capture::Pixels;
use client::stats::Shown;
use egui::{Color32, Rect, TextureHandle, ViewportId, pos2};
use session::timing::now_us;
use wgpu::Surface;
use winit::window::{Fullscreen, Window};
use wire::remote::{
    Abilities, CredentialsState, CursorMoved, CursorShape, Display, LogonSessions, Quality,
    SwitchState, pointer_button::Button,
};

use crate::{
    draw::{Canvas, Gpu},
    place::{Area, Desk, Placed, place},
    prints, sharing, shots, transfers,
    ui::{
        credentials::{self, Form},
        files,
        information::Facts,
        overlay::{self, Numbers},
        parts::{STRIP, Strip},
        printed, progress, theme,
        toolbar::{self, About, Monitor, View, Wish},
    },
};

/// How near the top edge the pointer brings the toolbar back, in points.
const EDGE: f32 = 4.0;
/// Nothing is drawn sooner after the last time than this.
/// The display does not hold drawing up, so something else has to.
pub const PACE: Duration = Duration::from_millis(8);
/// Before a graphics adapter that has enough to do is looked at again.
const BEHIND: Duration = Duration::from_millis(4);
/// The Statistics overlay is kept up to date this often.
pub const COUNT_EVERY: Duration = Duration::from_millis(500);

/// Which displays a window shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shows {
    /// All that have no window of their own.
    All,
    One(u32),
}

/// The newest picture of a display.
pub struct Latest {
    pub count: u64,
    /// `None` for one in memory.
    pub texture: Option<wgpu::Texture>,
    pub pixels: Pixels,
}

/// What is said in the middle of a window.
pub struct Message {
    pub title: String,
    pub more: String,
    /// Something goes on.
    pub busy: bool,
    /// What can be done; the first is the main one.
    pub choices: &'static [&'static str],
}

/// What all windows have in common.
pub struct Scene<'a> {
    /// Why keys stay here although somebody points at the picture.
    pub hint: Option<&'a str>,
    pub displays: &'a [Display],
    /// Those with a window of their own.
    pub popped: &'a [u32],
    pub latest: &'a HashMap<u32, Latest>,
    /// Small ones of those that are not shown.
    pub previews: &'a HashMap<u32, Latest>,
    pub quality: Quality,
    pub sessions: &'a LogonSessions,
    /// This computer's mouse and keyboard are its own.
    pub suspended: bool,
    /// This computer's desktop keeps some keys for itself.
    pub keeps_keys: bool,
    pub may_restart: bool,
    pub switches: &'a [SwitchState],
    pub cursors: &'a HashMap<u32, CursorMoved>,
    pub joined: bool,
    pub message: Option<&'a Message>,
    pub notice: Option<&'a str>,
    pub numbers: &'a Numbers,
    pub files: &'a transfers::State,
    pub abilities: &'a Abilities,
    pub credentials: Option<&'a CredentialsState>,
    pub device: &'a str,
    pub sharing: &'a sharing::State,
    pub no_sharing: Option<&'a str>,
    pub prints: &'a prints::State,
    pub shots: &'a shots::State,
    pub shot_of: u32,
    pub facts: &'a Facts,
    pub volume: u8,
}

/// What came of drawing a window.
#[derive(Default)]
pub struct Drawn {
    /// Which choice was made.
    pub chosen: Option<usize>,
    pub wish: Option<Wish>,
    /// The pictures that can be seen now.
    pub shown: Vec<Shown>,
}

pub struct Pane {
    pub shows: Shows,
    /// The first window, which has the toolbar.
    pub main: bool,
    pub window: Arc<Window>,
    canvas: Canvas,
    context: egui::Context,
    pub input: egui_winit::State,
    pub keyboard: Option<window::Keyboard>,
    /// The system had stopped to ask about keys, and has not asked since.
    pub deaf: bool,
    pub strip: Strip,
    /// Credentials that are asked for.
    pub form: Option<Form>,
    pub view: View,
    full_screen: bool,
    pub desk: Desk,
    pub placed: Placed,
    pub pointer: (f32, f32),
    /// The pointer is in this window.
    pub pointed: bool,
    /// The pointer was moved, which the device is yet to be told.
    pub moved: bool,
    /// The interface has the pointer, not the picture.
    pub over_interface: bool,
    /// Something is asked or there is no session: nothing is the picture's.
    kept: bool,
    /// Where the toolbar's strip ends.
    top: f32,
    /// Buttons that are held on the device.
    pub pressed: Vec<Button>,
    /// The device's cursor.
    cursor: Option<(TextureHandle, CursorShape)>,
    /// The pictures that were taken and are yet to be drawn.
    fresh: HashMap<u32, Shown>,
    pub draw_again: Option<Instant>,
    drawn: Option<Instant>,
}

/// The displays a window shows, of those there are.
pub fn shown_in(shows: Shows, displays: &[Display], popped: &[u32]) -> Vec<Display> {
    let is_in = |d: &&Display| match shows {
        Shows::All => !popped.contains(&d.id),
        Shows::One(id) => d.id == id,
    };
    displays.iter().filter(is_in).cloned().collect()
}

impl Pane {
    pub fn new(
        gpu: Rc<Gpu>,
        surface: Surface<'static>,
        window: Arc<Window>,
        shows: Shows,
        main: bool,
        view: View,
    ) -> Result<Self, String> {
        let context = egui::Context::default();
        theme::apply(&context)?;
        let input =
            egui_winit::State::new(context.clone(), ViewportId::ROOT, &window, None, None, None);
        let size = window.inner_size();
        Ok(Self {
            shows,
            main,
            canvas: Canvas::new(gpu, surface, size.width, size.height),
            window,
            context,
            input,
            keyboard: None,
            deaf: false,
            form: None,
            strip: Strip::default(),
            view,
            full_screen: false,
            desk: Desk::default(),
            placed: Placed::default(),
            pointer: (0.0, 0.0),
            pointed: false,
            moved: false,
            over_interface: false,
            kept: false,
            top: 0.0,
            pressed: Vec::new(),
            cursor: None,
            fresh: HashMap::new(),
            draw_again: Some(Instant::now()),
            drawn: None,
        })
    }

    /// Has the window drawn after `delay`, or sooner if that was asked for.
    pub fn redraw(&mut self, delay: Duration) {
        let Some(at) = Instant::now().checked_add(delay) else {
            return;
        };
        let at = self.drawn.map_or(at, |drawn| at.max(drawn + PACE));
        self.draw_again = Some(self.draw_again.map_or(at, |before| before.min(at)));
    }

    /// There is a new picture of a display it shows.
    pub fn take(&mut self, display: u32, way: Shown) {
        self.fresh.insert(display, way);
        // Several displays' pictures are drawn together: more often than the
        // screen can show, the driver would only pile them up.
        if self.drawn.is_none_or(|at| at.elapsed() >= PACE) {
            self.window.request_redraw();
        } else {
            self.redraw(Duration::ZERO);
        }
    }

    pub fn has_display(&self, display: u32) -> bool {
        self.desk.displays.iter().any(|d| d.id == display)
    }

    /// Whether the pointer is at the device's screen: now, not when the window
    /// was drawn, since when it may have left a panel or come to one.
    pub fn at_picture(&self) -> bool {
        !self.kept && !self.at_panel() && self.desk.has(&self.placed, self.pointer)
    }

    /// Whether somebody points at the picture, also while a question keeps
    /// what is done there from the device.
    pub fn is_over_picture(&self) -> bool {
        self.pointed && !self.at_panel() && self.desk.has(&self.placed, self.pointer)
    }

    /// Whether the pointer is at a part of the interface now.
    fn at_panel(&self) -> bool {
        self.interface_at(self.pointer)
    }

    fn interface_at(&self, at: (f32, f32)) -> bool {
        if at.1 < self.top {
            return true;
        }
        let layer = self.layer_at(at);
        layer.is_some_and(|l| l.order != egui::Order::Background)
    }

    /// What of the interface is on top there.
    pub fn layer_at(&self, at: (f32, f32)) -> Option<egui::LayerId> {
        let scale = egui_winit::pixels_per_point(&self.context, &self.window);
        self.context.layer_id_at(pos2(at.0 / scale, at.1 / scale))
    }

    pub fn shape(&mut self, shape: CursorShape) {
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

    /// The display the pointer is on or nearest to, and the pixel there.
    pub fn pixel(&self) -> Option<(u32, u32, u32)> {
        self.desk.pixel(&self.placed, self.pointer)
    }

    /// The display that is shown at this place of the window, and the pixel
    /// there; `None` beside the picture and on the interface.
    pub fn pixel_at(&self, at: (f32, f32)) -> Option<(u32, u32, u32)> {
        let is_there = self.desk.has(&self.placed, at) && !self.interface_at(at);
        is_there
            .then(|| self.desk.pixel(&self.placed, at))
            .flatten()
    }

    /// Shows what it is to show of the displays there are now.
    pub fn follow(&mut self, displays: &[Display], popped: &[u32]) {
        let displays = shown_in(self.shows, displays, popped);
        if displays != self.desk.displays {
            self.desk = Desk::of(displays);
        }
    }

    /// Has the newest pictures ready to be drawn, and no others.
    fn collect(&mut self, scene: &Scene<'_>) {
        // The panel that chooses among them shows them all.
        let all = self.is_choosing();
        let desk = &self.desk;
        let is_there = |id| scene.latest.contains_key(&id) || scene.previews.contains_key(&id);
        self.canvas
            .keep(|id| is_there(id) && (all || desk.displays.iter().any(|d| d.id == id)));
        // The small one will do until there is another.
        let small = scene.previews.iter();
        let small = small.filter(|(id, _)| !scene.latest.contains_key(id));
        for (id, latest) in scene.latest.iter().chain(small) {
            if all || desk.displays.iter().any(|d| d.id == *id) {
                self.canvas
                    .picture(*id, latest.count, latest.texture.as_ref(), &latest.pixels);
            }
        }
    }

    /// The panel that chooses among the monitors is open.
    pub fn is_choosing(&self) -> bool {
        self.main && self.strip.open == Some(toolbar::VIEW)
    }

    fn monitors(&self, scene: &Scene<'_>) -> Vec<Monitor> {
        let monitor = |(number, d): (usize, &Display)| Monitor {
            number,
            display: d.clone(),
            picture: self.canvas.picture_id(d.id),
            popped: scene.popped.contains(&d.id),
        };
        (1..).zip(scene.displays).map(monitor).collect()
    }

    pub fn draw(&mut self, scene: &Scene<'_>) -> Drawn {
        if self.canvas.is_behind() {
            self.draw_again = Some(Instant::now() + BEHIND);
            return Drawn::default();
        }
        self.collect(scene);
        let input = self.input.take_egui_input(&self.window);
        let context = self.context.clone();
        let scale = egui_winit::pixels_per_point(&context, &self.window);
        let size = self.window.inner_size();
        self.canvas.resize(size.width, size.height);
        let mut done = Drawn::default();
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
        self.placed = place(self.desk.size, room, self.view.zoom, self.pointer);
        let has_picture = self
            .desk
            .displays
            .iter()
            .any(|d| self.canvas.picture_id(d.id).is_some());
        let monitors = self.monitors(scene);
        let mut dialog_wish = None;
        let output = context.run_ui(input, |ui| {
            let context = ui.ctx().clone();
            let painter = ui.painter().clone();
            let all = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(width, height) / scale);
            painter.rect_filled(all, 0.0, theme::AROUND);
            self.pictures(&painter.with_clip_rect(all), scale, scene);
            if strip > 0.0 {
                let bar = Rect::from_min_size(all.min, egui::vec2(all.width(), strip));
                painter.rect_filled(bar, 0.0, theme::PAGE);
            }
            if self.view.statistics {
                overlay::statistics(&context, scene.numbers, strip);
            }
            let wanted = !self.full_screen
                || self.strip.open.is_some()
                || self.pointer.1 / scale < EDGE
                || (self.over_interface && self.pointer.1 / scale < STRIP + EDGE);
            if wanted {
                let (view, now) = (&mut self.view, self.placed.scale);
                done.wish = if self.main {
                    let about = About {
                        scale: now,
                        monitors: &monitors,
                        shows: self.shows,
                        quality: scene.quality,
                        sessions: scene.sessions,
                        suspended: scene.suspended,
                        keeps_keys: scene.keeps_keys,
                        may_restart: scene.may_restart,
                        switches: scene.switches,
                        files: scene.files,
                        abilities: scene.abilities,
                        joined: scene.joined,
                        credentials: scene.credentials,
                        sharing: scene.sharing,
                        no_sharing: scene.no_sharing,
                        shots: scene.shots,
                        shot_of: scene.shot_of,
                        facts: scene.facts,
                        volume: scene.volume,
                    };
                    toolbar::show(&context, &mut self.strip, view, &about)
                } else {
                    let number = monitors
                        .iter()
                        .find(|m| self.shows == Shows::One(m.display.id));
                    toolbar::bar(&context, number.map_or(0, |m| m.number), view, now)
                };
            }
            if self.main && scene.joined {
                let asked = scene.files.asked.front();
                let browser = scene.files.browser.as_ref();
                let done = match (asked, browser) {
                    (Some(exists), _) => files::question(&context, exists, scene.files.for_all),
                    (_, Some(b)) => files::browser(&context, scene.device, b),
                    _ => None,
                };
                dialog_wish = done.map(Wish::Files);
                if let Some(form) = self.form.as_mut().filter(|_| dialog_wish.is_none()) {
                    let stored = scene.credentials.is_some_and(|s| s.stored);
                    let done = credentials::form(&context, scene.device, stored, form);
                    dialog_wish = done.map(Wish::Credentials);
                }
            }
            if self.main {
                let card = progress::show(&context, scene.files);
                if card.opened {
                    self.strip.pin(toolbar::FILES);
                }
                let above = if card.height > 0.0 {
                    card.height + 8.0
                } else {
                    0.0
                };
                let print = printed::show(&context, scene.prints, above).map(Wish::Print);
                let wish = card.wish.map(Wish::Files).or(print);
                dialog_wish = dialog_wish.take().or(wish);
            }
            if let Some(m) = scene.message {
                if has_picture {
                    let dim = Color32::from_black_alpha(150);
                    painter.rect_filled(all, 0.0, dim);
                }
                done.chosen = overlay::state(&context, &m.title, &m.more, m.busy, m.choices);
            }
            if scene.message.is_some_and(|m| m.busy) {
                // The time that has passed is said.
                context.request_repaint_after(Duration::from_millis(200));
            }
            if let Some(text) = scene.notice {
                overlay::notice(&context, text);
                context.request_repaint_after(Duration::from_millis(500));
            }
            if let Some(text) = scene.hint {
                overlay::hint(&context, text, scene.notice.is_some());
            }
            let informs = self.strip.open == Some(toolbar::INFORMATION);
            if self.view.statistics || informs {
                context.request_repaint_after(COUNT_EVERY);
            }
        });
        done.wish = dialog_wish.or(done.wish);
        let asked = scene.message.is_some_and(|m| !m.choices.is_empty())
            || (self.main && (scene.files.is_modal() || self.form.is_some()));
        self.kept = (scene.message.is_some() && !scene.joined) || asked;
        self.top = top;
        self.over_interface = context.is_pointer_over_egui() || self.kept || self.pointer.1 < top;
        self.input
            .handle_platform_output(&self.window, output.platform_output);
        // The device's own cursor is there instead.
        let theirs = scene.joined && !scene.suspended;
        let hidden = theirs && self.cursor.is_some() && self.at_picture();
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
        if drawn {
            let at = now_us();
            done.shown = self.fresh.drain().map(|(_, s)| s).collect();
            for shown in &mut done.shown {
                shown.at[6] = at;
            }
        }
        done
    }

    fn pictures(&self, painter: &egui::Painter, scale: f32, scene: &Scene<'_>) {
        let rect = |a: Area| {
            Rect::from_min_size(
                pos2(a.x / scale, a.y / scale),
                egui::vec2(a.width, a.height) / scale,
            )
        };
        let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        for display in &self.desk.displays {
            let at = self.desk.area(display, &self.placed);
            if let Some(id) = self.canvas.picture_id(display.id) {
                painter.image(id, rect(at), whole, Color32::WHITE);
            }
            let cursor = scene.cursors.get(&display.id).filter(|c| c.visible);
            let (Some(cursor), Some((texture, shape))) = (cursor, &self.cursor) else {
                continue;
            };
            if !scene.joined {
                continue;
            }
            #[allow(clippy::cast_precision_loss)]
            let of = {
                let size = self.placed.scale;
                Area {
                    x: (at.x + (cursor.x as f32 - shape.hot_x as f32) * size).round(),
                    y: (at.y + (cursor.y as f32 - shape.hot_y as f32) * size).round(),
                    width: shape.width as f32 * size,
                    height: shape.height as f32 * size,
                }
            };
            painter
                .with_clip_rect(rect(at).intersect(painter.clip_rect()))
                .image(texture.id(), rect(of), whole, Color32::WHITE);
        }
    }
}
