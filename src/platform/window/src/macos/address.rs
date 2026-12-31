// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Addresses that macOS has this program open. They come as messages, to
//! whichever of its processes runs already, or else to one that is started for
//! it.

#![allow(unsafe_code)]

use objc2::{AnyThread, DefinedClass, define_class, msg_send, rc::Retained, sel};
use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager, NSObject};

/// `kInternetEventClass` and `kAEGetURL`, which are the same, and
/// `keyDirectObject`.
const GET_URL: u32 = u32::from_be_bytes(*b"GURL");
const WHAT: u32 = u32::from_be_bytes(*b"----");

define_class!(
    // SAFETY: an object as any other, that adds nothing to its class's rules.
    #[unsafe(super(NSObject))]
    #[ivars = Box<dyn Fn(String)>]
    struct Opener;

    impl Opener {
        // SAFETY: the method is as the system calls it.
        #[unsafe(method(open:with:))]
        fn open(&self, event: &NSAppleEventDescriptor, _: &NSAppleEventDescriptor) {
            let what = event.paramDescriptorForKeyword(WHAT);
            if let Some(address) = what.and_then(|w| w.stringValue()) {
                (self.ivars())(address.to_string());
            }
        }
    }
);

/// From now on `open` is told of every address, on the first thread, once that
/// has its loop.
pub fn on_address(open: impl Fn(String) + 'static) {
    let opener = Opener::alloc().set_ivars(Box::new(open));
    // SAFETY: an object is begun with this.
    let opener: Retained<Opener> = unsafe { msg_send![super(opener), init] };
    // SAFETY: the object has that method, and is there for good: the system does
    // not keep it by itself.
    unsafe {
        NSAppleEventManager::sharedAppleEventManager()
            .setEventHandler_andSelector_forEventClass_andEventID(
                &opener,
                sel!(open:with:),
                GET_URL,
                GET_URL,
            );
    }
    std::mem::forget(opener);
}
