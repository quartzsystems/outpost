// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A small window that tells or asks whoever is at a device something: what
//! it says and its buttons are drawn here, the same on every system. It takes
//! no keys, so that nobody answers with what they were just typing.

mod draw;

use std::{
    sync::{Arc, Mutex, PoisonError, mpsc},
    thread,
    time::{Duration, Instant},
};

use crate::{Bitmap, Error, platform::panel::Window};

/// How often it is brought to the top and looked after.
const EVERY: Duration = Duration::from_millis(50);
/// While the desktop changes there may be none to show it on for so long.
const PATIENCE: Duration = Duration::from_secs(5);

/// Where it is at first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Middle,
    /// At the top, in the middle.
    Top,
    /// Below at the right.
    Corner,
}

/// What it says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    /// In bold; empty: none.
    pub title: String,
    pub lines: Vec<String>,
    /// The first one stands out.
    pub buttons: Vec<String>,
    /// Said before the seconds that are left, and when none are.
    pub left: Option<(String, Instant)>,
    pub place: Place,
    /// Lines and buttons beside each other, as a bar.
    pub is_bar: bool,
}

/// A part of the screen, in its pixels.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Area {
    fn has(&self, x: i32, y: i32) -> bool {
        (self.x..self.x + self.width).contains(&x) && (self.y..self.y + self.height).contains(&y)
    }
}

/// What the mouse did to it, in pixels of the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mouse {
    Down(i32, i32),
    Moved(i32, i32),
    Up(i32, i32),
}

/// The window, for as long as this is there.
pub struct Panel {
    end: Option<mpsc::Sender<()>>,
    rests: Arc<Mutex<bool>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Panel {
    /// Shows it, without taking the keyboard from what people do. `pressed` is
    /// told which button was.
    pub fn open(card: Card, pressed: impl FnMut(usize) + Send + 'static) -> Result<Self, Error> {
        let (end, ended) = mpsc::channel();
        let (say, said) = mpsc::channel();
        let rests = Arc::new(Mutex::new(false));
        let resting = rests.clone();
        let thread = thread::spawn(move || {
            let mut shown = match Shown::begin(card) {
                Ok(shown) => shown,
                Err(e) => {
                    let _ = say.send(Err(e));
                    return;
                }
            };
            let _ = say.send(Ok(()));
            shown.keep(&ended, &resting, pressed);
        });
        match said.recv() {
            Ok(Ok(())) => Ok(Self {
                end: Some(end),
                rests,
                thread: Some(thread),
            }),
            Ok(Err(e)) => Err(e),
            Err(_) => Err(Error::Failed("the window has ended".into())),
        }
    }

    /// Whether something else is to be on top of it now.
    pub fn rest(&self, rests: bool) {
        *self.rests.lock().unwrap_or_else(PoisonError::into_inner) = rests;
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        drop(self.end.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Where a window of this size goes.
fn placed(place: Place, screen: Area, (width, height): (i32, i32), gap: i32) -> Area {
    let middle = screen.x + (screen.width - width) / 2;
    let (x, y) = match place {
        Place::Middle => (middle, screen.y + (screen.height - height) / 2),
        Place::Top => (middle, screen.y + gap / 2),
        Place::Corner => (
            screen.x + screen.width - width - gap,
            screen.y + screen.height - height - gap,
        ),
    };
    Area {
        x,
        y,
        width,
        height,
    }
}

/// As near as it can be and still be seen whole.
fn within(area: Area, screen: Area) -> Area {
    let keep = |v: i32, low: i32, room: i32| v.min(low + room).max(low);
    Area {
        x: keep(area.x, screen.x, screen.width - area.width),
        y: keep(area.y, screen.y, screen.height - area.height),
        ..area
    }
}

/// What the mouse is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hold {
    Nothing,
    Button(usize),
    /// Moving it, from this far inside.
    Window(i32, i32),
}

/// What comes of the mouse.
#[derive(Debug, PartialEq, Eq)]
enum Done {
    Nothing,
    Pressed(usize),
    MovedTo(i32, i32),
}

/// A button is pressed where the mouse goes down and up on it.
fn mouse(hold: &mut Hold, buttons: &[Area], at: Area, mouse: Mouse) -> Done {
    let inside = |x: i32, y: i32| (x - at.x, y - at.y);
    let button = |x, y| {
        let (x, y) = inside(x, y);
        buttons.iter().position(|b| b.has(x, y))
    };
    match mouse {
        Mouse::Down(x, y) => {
            let (dx, dy) = inside(x, y);
            *hold = button(x, y).map_or(Hold::Window(dx, dy), Hold::Button);
            Done::Nothing
        }
        Mouse::Moved(x, y) => match *hold {
            Hold::Window(dx, dy) => Done::MovedTo(x - dx, y - dy),
            _ => Done::Nothing,
        },
        Mouse::Up(x, y) => match std::mem::replace(hold, Hold::Nothing) {
            Hold::Button(b) if button(x, y) == Some(b) => Done::Pressed(b),
            _ => Done::Nothing,
        },
    }
}

struct Shown {
    card: Card,
    pen: draw::Pen,
    window: Window,
    at: Area,
    buttons: Vec<Area>,
    hold: Hold,
    /// The seconds it says.
    left: Option<u64>,
}

impl Shown {
    fn begin(card: Card) -> Result<Self, Error> {
        Window::prepare()?;
        let mut pen = draw::Pen::new()?;
        let left = left(&card);
        let (screen, scale) = Window::screen()?;
        let drawn = pen.draw(&card, left, scale);
        let size = (
            drawn.bitmap.width.cast_signed(),
            drawn.bitmap.height.cast_signed(),
        );
        let gap = draw::whole(24.0 * scale);
        let at = placed(card.place, screen, size, gap);
        Ok(Self {
            window: Window::open(at, drawn.bitmap)?,
            card,
            pen,
            at,
            buttons: drawn.buttons,
            hold: Hold::Nothing,
            left,
        })
    }

    /// Opens it anew where people are now. It keeps its place on the screen.
    fn follow(&mut self) -> Result<(), Error> {
        self.window.close();
        let next = Self::begin(self.card.clone())?;
        *self = next;
        Ok(())
    }

    fn redraw(&mut self) -> Result<(), Error> {
        let (_, scale) = Window::screen()?;
        let drawn = self.pen.draw(&self.card, self.left, scale);
        let (width, height) = (
            drawn.bitmap.width.cast_signed(),
            drawn.bitmap.height.cast_signed(),
        );
        self.at = Area {
            width,
            height,
            ..self.at
        };
        self.buttons = drawn.buttons;
        self.window.show(self.at, drawn.bitmap)
    }

    fn keep(
        &mut self,
        ended: &mpsc::Receiver<()>,
        rests: &Mutex<bool>,
        mut pressed: impl FnMut(usize),
    ) {
        let mut good = Instant::now();
        while ended.recv_timeout(EVERY) == Err(mpsc::RecvTimeoutError::Timeout) {
            for event in self.window.events() {
                match mouse(&mut self.hold, &self.buttons, self.at, event) {
                    Done::Pressed(button) => pressed(button),
                    Done::MovedTo(x, y) => {
                        if let Ok((screen, _)) = Window::screen_at(x, y) {
                            self.at = within(Area { x, y, ..self.at }, screen);
                            self.window.place(self.at);
                        }
                    }
                    Done::Nothing => {}
                }
            }
            let now = left(&self.card);
            let rests = *rests.lock().unwrap_or_else(PoisonError::into_inner);
            // Closed by somebody, on a desktop that is not shown any more, or
            // on a monitor that is gone.
            let done = if self.window.is_lost() || !self.is_seen() {
                self.follow()
            } else if now != self.left {
                self.left = now;
                self.redraw()
            } else {
                Ok(())
            };
            match done {
                Ok(()) => good = Instant::now(),
                // It comes back when there is a desktop again.
                Err(e) if good.elapsed() > PATIENCE => {
                    tracing::debug!(error = %e, "nothing can be shown to whoever is there");
                    good = Instant::now();
                }
                Err(_) => {}
            }
            if !rests {
                self.window.raise();
            }
        }
    }

    /// Whether its middle is on a monitor.
    fn is_seen(&self) -> bool {
        let (x, y) = (
            self.at.x + self.at.width / 2,
            self.at.y + self.at.height / 2,
        );
        Window::screen_at(x, y).map_or(true, |(screen, _)| screen.has(x, y))
    }
}

/// The seconds that are left, begun ones too.
fn left(card: &Card) -> Option<u64> {
    let (_, until) = card.left.as_ref()?;
    let left = until.saturating_duration_since(Instant::now());
    Some(left.as_millis().div_ceil(1000).try_into().unwrap_or(0))
}

/// As the system's windows want it: opaque.
fn opaque(mut bitmap: Bitmap) -> Bitmap {
    for pixel in bitmap.data.as_chunks_mut::<4>().0 {
        pixel[3] = 255;
    }
    bitmap
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Area = Area {
        x: 100,
        y: 0,
        width: 1000,
        height: 800,
    };

    #[test]
    fn each_has_its_place_and_stays_on_the_screen() {
        let at = |place| {
            let a = placed(place, SCREEN, (200, 100), 20);
            (a.x, a.y)
        };
        assert_eq!(at(Place::Middle), (500, 350));
        assert_eq!(at(Place::Top), (500, 10));
        assert_eq!(at(Place::Corner), (880, 680));
        let moved = |x, y| {
            let area = Area {
                x,
                y,
                width: 200,
                height: 100,
            };
            let a = within(area, SCREEN);
            (a.x, a.y)
        };
        assert_eq!(moved(0, -50), (100, 0));
        assert_eq!(moved(1050, 790), (900, 700));
        assert_eq!(moved(300, 300), (300, 300));
    }

    #[test]
    fn a_button_is_pressed_where_the_mouse_goes_down_and_up_on_it() {
        let button = |x| Area {
            x,
            y: 10,
            width: 20,
            height: 10,
        };
        let buttons = [button(10), button(50)];
        let at = Area {
            x: 1000,
            y: 500,
            width: 100,
            height: 40,
        };
        let mut hold = Hold::Nothing;
        let mut all = |events: &[Mouse]| {
            let done = events.iter().map(|e| mouse(&mut hold, &buttons, at, *e));
            done.last().unwrap_or(Done::Nothing)
        };
        let (first, second) = ((1015, 515), (1055, 515));
        let down = |(x, y)| Mouse::Down(x, y);
        let up = |(x, y)| Mouse::Up(x, y);
        assert_eq!(all(&[down(first), up(first)]), Done::Pressed(0));
        assert_eq!(all(&[down(second), up(second)]), Done::Pressed(1));
        assert_eq!(all(&[down(first), up(second)]), Done::Nothing);
        assert_eq!(all(&[up(first)]), Done::Nothing);
        // Anywhere else it is moved.
        let moved = [Mouse::Down(1002, 501), Mouse::Moved(900, 400)];
        assert_eq!(all(&moved), Done::MovedTo(898, 399));
        assert_eq!(all(&[Mouse::Up(1015, 515)]), Done::Nothing);
        assert_eq!(all(&[Mouse::Moved(1, 1)]), Done::Nothing);
    }
}
