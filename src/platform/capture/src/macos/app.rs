// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! AppKit, for a program that is started without any window. All of it happens
//! on the thread that the program began with.

use std::{process::exit, thread};

use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};

/// Gives the program's first thread to AppKit, and does the work on another.
/// The program ends with what that returns.
pub fn run_app(work: impl FnOnce() -> i32 + Send + 'static) -> ! {
    let Some(main) = MainThreadMarker::new() else {
        // Without that thread there are no windows, but all the rest.
        exit(work());
    };
    let app = NSApplication::sharedApplication(main);
    // Neither in the Dock nor with a menu.
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    thread::spawn(move || exit(work()));
    app.run();
    exit(0)
}
