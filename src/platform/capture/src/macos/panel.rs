// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The window of a panel, on every space and above what fills the screen.

use std::sync::{Arc, Mutex, PoisonError};

use dispatch2::{MainThreadBound, run_on_main};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained};
use objc2_app_kit::{
    NSBackingStoreType, NSEvent, NSPanel, NSScreen, NSScreenSaverWindowLevel, NSView,
    NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};

use super::board::image;
use crate::{
    Bitmap, Error,
    panel::{Area, Mouse},
};

type Events = Arc<Mutex<Vec<Mouse>>>;

/// How many pixels a point has, and how high the first screen is in points:
/// AppKit measures from below there.
fn measures(main: MainThreadMarker) -> (f64, f64) {
    let screens = NSScreen::screens(main);
    screens.iter().next().map_or((1.0, 0.0), |s| {
        (s.backingScaleFactor(), s.frame().size.height)
    })
}

#[allow(clippy::cast_possible_truncation)]
fn pixels(points: f64, scale: f64) -> i32 {
    (points * scale).round() as i32
}

fn at_mouse(main: MainThreadMarker) -> (i32, i32) {
    let (scale, height) = measures(main);
    let at = NSEvent::mouseLocation();
    (pixels(at.x, scale), pixels(height - at.y, scale))
}

define_class!(
    // SAFETY: a view as any other, only for the first thread.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Events]
    struct Face;

    impl Face {
        // SAFETY: these are as `NSResponder` and `NSView` have them.
        #[unsafe(method(acceptsFirstMouse:))]
        fn first(&self, _: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseDown:))]
        fn down(&self, _: &NSEvent) {
            self.note(Mouse::Down);
        }

        #[unsafe(method(mouseDragged:))]
        fn dragged(&self, _: &NSEvent) {
            self.note(Mouse::Moved);
        }

        #[unsafe(method(mouseUp:))]
        fn up(&self, _: &NSEvent) {
            self.note(Mouse::Up);
        }
    }
);

impl Face {
    fn note(&self, what: fn(i32, i32) -> Mouse) {
        let (x, y) = at_mouse(self.mtm());
        let mut events = self.ivars().lock().unwrap_or_else(PoisonError::into_inner);
        events.push(what(x, y));
    }
}

pub struct Window {
    panel: Arc<MainThreadBound<Retained<NSPanel>>>,
    events: Events,
}

/// Where that is in AppKit's points.
fn placed(main: MainThreadMarker, at: Area) -> CGRect {
    let (scale, height) = measures(main);
    let points = |v: i32| f64::from(v) / scale;
    CGRect::new(
        CGPoint::new(points(at.x), height - points(at.y + at.height)),
        CGSize::new(points(at.width), points(at.height)),
    )
}

fn draw(panel: &NSPanel, picture: &Bitmap) {
    let layer = panel.contentView().and_then(|v| v.layer());
    if let Some((layer, image)) = layer.zip(image(picture)) {
        // SAFETY: an image is what a layer shows.
        unsafe { layer.setContents(Some(image.as_ref())) };
    }
}

fn make(main: MainThreadMarker, at: Area, picture: &Bitmap, events: Events) -> Retained<NSPanel> {
    let style = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
    let place = placed(main, at);
    // SAFETY: a window that is not released by closing it: this holds it.
    let panel: Retained<NSPanel> = unsafe {
        let panel = msg_send![
            NSPanel::alloc(main),
            initWithContentRect: place,
            styleMask: style,
            backing: NSBackingStoreType::Buffered,
            defer: false,
        ];
        let panel: Retained<NSPanel> = panel;
        panel.setReleasedWhenClosed(false);
        panel
    };
    let face = Face::alloc(main).set_ivars(events);
    let inside = CGRect::new(CGPoint::ZERO, place.size);
    // SAFETY: a view is begun with this.
    let face: Retained<Face> = unsafe { msg_send![super(face), initWithFrame: inside] };
    face.setWantsLayer(true);
    panel.setContentView(Some(&face));
    panel.setHidesOnDeactivate(false);
    panel.setHasShadow(true);
    panel.setLevel(NSScreenSaverWindowLevel);
    panel.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::FullScreenAuxiliary,
    );
    draw(&panel, picture);
    panel.orderFrontRegardless();
    panel
}

impl Window {
    pub fn prepare() -> Result<(), Error> {
        Ok(())
    }

    /// The screen with the mouse, without the menu bar, and its scale.
    pub fn screen() -> Result<(Area, f32), Error> {
        let (x, y) = run_on_main(at_mouse);
        Self::screen_at(x, y)
    }

    #[allow(clippy::cast_possible_truncation)]
    pub fn screen_at(x: i32, y: i32) -> Result<(Area, f32), Error> {
        let (areas, scale) = run_on_main(|main| {
            let (scale, height) = measures(main);
            let area = |s: Retained<NSScreen>| {
                let CGRect { origin, size } = s.visibleFrame();
                Area {
                    x: pixels(origin.x, scale),
                    y: pixels(height - origin.y - size.height, scale),
                    width: pixels(size.width, scale),
                    height: pixels(size.height, scale),
                }
            };
            let areas: Vec<Area> = NSScreen::screens(main).iter().map(area).collect();
            (areas, scale)
        });
        let far = |a: &Area| {
            let out = |v: i32, low: i32, size: i32| (low - v).max(v - (low + size - 1)).max(0);
            out(x, a.x, a.width).saturating_add(out(y, a.y, a.height))
        };
        let nearest = areas.into_iter().min_by_key(far);
        let area = nearest.ok_or_else(|| Error::Lost("there is no screen".into()))?;
        Ok((area, scale as f32))
    }

    #[allow(clippy::unnecessary_wraps)]
    pub fn open(at: Area, picture: Bitmap) -> Result<Self, Error> {
        let events = Events::default();
        let theirs = events.clone();
        let panel =
            run_on_main(move |main| MainThreadBound::new(make(main, at, &picture, theirs), main));
        Ok(Self {
            panel: Arc::new(panel),
            events,
        })
    }

    #[allow(clippy::unnecessary_wraps)]
    pub fn show(&mut self, at: Area, picture: Bitmap) -> Result<(), Error> {
        self.place(at);
        self.panel.get_on_main(|panel| draw(panel, &picture));
        Ok(())
    }

    pub fn place(&mut self, at: Area) {
        let panel = self.panel.clone();
        run_on_main(move |main| {
            panel.get(main).setFrame_display(placed(main, at), true);
        });
    }

    /// Its level is above all others already.
    pub fn raise(&mut self) {}

    pub fn events(&mut self) -> Vec<Mouse> {
        std::mem::take(&mut *self.events.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub fn is_lost(&self) -> bool {
        false
    }

    pub fn close(&mut self) {
        self.panel.get_on_main(|panel| panel.close());
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        self.close();
    }
}
