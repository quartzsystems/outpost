// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A small window that asks whoever is at this Mac something.

use dispatch2::run_on_main;
use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSApplication, NSFloatingWindowLevel};
use objc2_foundation::NSString;

/// Shows it until somebody chooses, and says what: a number of `choices`, of
/// which the first is chosen with Return. Needs [`crate::run_app`].
pub fn ask(title: &str, more: &str, choices: &[&str]) -> usize {
    run_on_main(|main| {
        let alert = NSAlert::new(main);
        alert.setMessageText(&NSString::from_str(title));
        alert.setInformativeText(&NSString::from_str(more));
        for choice in choices {
            alert.addButtonWithTitle(&NSString::from_str(choice));
        }
        // This program is not the one in front, and has nothing in the Dock to
        // find the window by.
        alert.window().setLevel(NSFloatingWindowLevel);
        #[allow(deprecated)]
        NSApplication::sharedApplication(main).activateIgnoringOtherApps(true);
        let chosen = alert.runModal() - NSAlertFirstButtonReturn;
        usize::try_from(chosen).unwrap_or(choices.len())
    })
}
