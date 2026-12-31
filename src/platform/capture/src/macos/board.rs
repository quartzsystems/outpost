// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A window on a device that shows the technician's own screen. Whoever is
//! there moves it, sizes it and closes it; it takes no other input.

use std::{
    cell::RefCell,
    sync::{Arc, Mutex, PoisonError},
};

use dispatch2::{DispatchQueue, MainThreadBound, run_on_main};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained,
    runtime::ProtocolObject,
};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSEvent, NSFloatingWindowLevel, NSScreen, NSWindow,
    NSWindowDelegate, NSWindowStyleMask,
};
use objc2_core_foundation::{CFData, CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage, CGImageAlphaInfo,
    CGImageByteOrderInfo, kCGColorSpaceSRGB,
};
use objc2_foundation::{NSNotification, NSObject, NSObjectProtocol, NSString};
use objc2_quartz_core::kCAGravityResizeAspect;

use crate::{Bitmap, Error};

type Closed = Box<dyn FnOnce() + Send>;

define_class!(
    // SAFETY: an object as any other, only for the first thread.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = RefCell<Option<Closed>>]
    struct Watcher;

    // SAFETY: it has nothing of its own to say.
    unsafe impl NSObjectProtocol for Watcher {}

    // SAFETY: the method is as the protocol has it.
    unsafe impl NSWindowDelegate for Watcher {
        #[unsafe(method(windowWillClose:))]
        fn closes(&self, _: &NSNotification) {
            let closed = self.ivars().borrow_mut().take();
            if let Some(closed) = closed {
                closed();
            }
        }
    }
);

struct Shown {
    window: Retained<NSWindow>,
    watcher: Retained<Watcher>,
}

/// The window, for as long as this is there.
pub struct Board {
    shown: Arc<MainThreadBound<Shown>>,
    newest: Arc<Mutex<Option<Arc<Bitmap>>>>,
}

/// Two thirds of the display that has the mouse, in its middle.
fn place(main: MainThreadMarker) -> CGRect {
    let at = NSEvent::mouseLocation();
    let has_mouse = |s: &Retained<NSScreen>| {
        let CGRect { origin, size } = s.frame();
        (origin.x..origin.x + size.width).contains(&at.x)
            && (origin.y..origin.y + size.height).contains(&at.y)
    };
    let screen = NSScreen::screens(main).iter().find(has_mouse);
    let screen = screen.or_else(|| NSScreen::mainScreen(main));
    let all = screen.map_or(CGRect::new(CGPoint::ZERO, CGSize::new(900.0, 600.0)), |s| {
        s.visibleFrame()
    });
    let size = CGSize::new(
        (all.size.width * 2.0 / 3.0).max(320.0),
        (all.size.height * 2.0 / 3.0).max(240.0),
    );
    let middle = CGPoint::new(
        all.origin.x + (all.size.width - size.width) / 2.0,
        all.origin.y + (all.size.height - size.height) / 2.0,
    );
    CGRect::new(middle, size)
}

fn make(main: MainThreadMarker, title: &str, closed: Closed) -> Shown {
    let style = NSWindowStyleMask::Titled
        | NSWindowStyleMask::Closable
        | NSWindowStyleMask::Miniaturizable
        | NSWindowStyleMask::Resizable;
    // SAFETY: a window that is not released by closing it: this holds it.
    let window = unsafe {
        let window = NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(main),
            place(main),
            style,
            NSBackingStoreType::Buffered,
            false,
        );
        window.setReleasedWhenClosed(false);
        window
    };
    window.setTitle(&NSString::from_str(title));
    window.setBackgroundColor(Some(&NSColor::blackColor()));
    // Before the others, without taking the keyboard from what people do.
    window.setLevel(NSFloatingWindowLevel);
    if let Some(view) = window.contentView() {
        view.setWantsLayer(true);
        if let Some(layer) = view.layer() {
            // SAFETY: one of the system's own names.
            layer.setContentsGravity(unsafe { kCAGravityResizeAspect });
        }
    }
    let watcher = Watcher::alloc(main).set_ivars(RefCell::new(Some(closed)));
    // SAFETY: an object is begun with this.
    let watcher: Retained<Watcher> = unsafe { msg_send![super(watcher), init] };
    window.setDelegate(Some(ProtocolObject::from_ref(&*watcher)));
    window.orderFrontRegardless();
    Shown { window, watcher }
}

/// The picture as the system draws it.
pub(super) fn image(bitmap: &Bitmap) -> Option<CFRetained<CGImage>> {
    let data = CFData::from_bytes(&bitmap.data);
    let provider = CGDataProvider::with_cf_data(Some(&data))?;
    // Blue comes first, and the fourth byte means nothing.
    let order = CGImageByteOrderInfo::Order32Little.0 | CGImageAlphaInfo::NoneSkipFirst.0;
    // SAFETY: the data has as many bytes as is said, and is kept by the image.
    unsafe {
        let space = CGColorSpace::with_name(Some(kCGColorSpaceSRGB));
        CGImage::new(
            bitmap.width as usize,
            bitmap.height as usize,
            8,
            32,
            bitmap.row(),
            space.as_deref(),
            CGBitmapInfo(order),
            Some(&provider),
            std::ptr::null(),
            true,
            CGColorRenderingIntent::RenderingIntentDefault,
        )
    }
}

impl Board {
    /// Opens it. `closed` is told once if somebody there closes it.
    pub fn open(title: &str, closed: impl FnOnce() + Send + 'static) -> Result<Self, Error> {
        let title = title.replace(char::is_control, " ");
        let shown = run_on_main(move |main| {
            MainThreadBound::new(make(main, &title, Box::new(closed)), main)
        });
        Ok(Self {
            shown: Arc::new(shown),
            newest: Arc::default(),
        })
    }

    /// Shows a picture, as large as the window has room for.
    pub fn show(&self, picture: Arc<Bitmap>) {
        let mut newest = self.newest.lock().unwrap_or_else(PoisonError::into_inner);
        // One that waits to be drawn is replaced, not queued.
        if newest.replace(picture).is_some() {
            return;
        }
        drop(newest);
        let (shown, newest) = (self.shown.clone(), self.newest.clone());
        DispatchQueue::main().exec_async(move || {
            let picture = newest.lock().unwrap_or_else(PoisonError::into_inner).take();
            let Some(main) = MainThreadMarker::new() else {
                return;
            };
            let view = shown.get(main).window.contentView();
            let layer = view.and_then(|v| v.layer());
            if let Some((layer, image)) = layer.zip(picture.and_then(|p| image(&p))) {
                // SAFETY: an image is what a layer shows.
                unsafe { layer.setContents(Some(image.as_ref())) };
            }
        });
    }
}

impl Drop for Board {
    fn drop(&mut self) {
        self.shown.get_on_main(|shown| {
            // Nobody there has closed it.
            shown.watcher.ivars().borrow_mut().take();
            shown.window.close();
        });
    }
}
