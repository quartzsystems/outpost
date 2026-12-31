// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A Mac's clipboard. It says how often it was changed, and nothing by itself.

#![allow(unsafe_code)]

use std::{
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use objc2::AnyThread;
use objc2::rc::{Retained, autoreleasepool};
use objc2_app_kit::{
    NSBitmapImageFileType, NSBitmapImageRep, NSImage, NSPasteboard, NSPasteboardTypeFileURL,
    NSPasteboardTypePNG, NSPasteboardTypeString, NSPasteboardTypeTIFF,
};
use objc2_foundation::{NSData, NSDictionary, NSString};

use super::{Clipboard, Copied, Hear, MOST, MOST_PICTURE, Put};
use crate::Error;

const LOOK_EVERY: Duration = Duration::from_millis(200);
/// What programs write beside what is not to be kept: the names that they agreed
/// on.
const SECRET: [&str; 2] = [
    "org.nspasteboard.ConcealedType",
    "org.nspasteboard.TransientType",
];

/// The system has one object for the clipboard in each program, which is not for
/// several threads at once. Whoever uses it holds this.
static IN_USE: Mutex<()> = Mutex::new(());

fn in_use() -> MutexGuard<'static, ()> {
    IN_USE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Of the clipboard: the count that was seen last, or that this has made.
type Seen = Arc<Mutex<isize>>;

struct System {
    seen: Seen,
    over: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

pub fn open(hear: Hear) -> Result<Box<dyn Clipboard>, Error> {
    let count = {
        let _alone = in_use();
        autoreleasepool(|_| NSPasteboard::generalPasteboard().changeCount())
    };
    let (seen, over) = (
        Arc::new(Mutex::new(count)),
        Arc::new(AtomicBool::new(false)),
    );
    let (last, ends) = (seen.clone(), over.clone());
    let thread = thread::Builder::new()
        .name("clipboard".into())
        .spawn(move || {
            while !ends.load(Ordering::Relaxed) {
                let news = {
                    let _alone = in_use();
                    autoreleasepool(|_| news(&last))
                };
                if let Some(copied) = news {
                    hear(copied);
                }
                thread::park_timeout(LOOK_EVERY);
            }
        })
        .map_err(|e| Error(e.to_string()))?;
    Ok(Box::new(System {
        seen,
        over,
        thread: Some(thread),
    }))
}

/// What was copied since it was looked last.
fn news(seen: &Seen) -> Option<Copied> {
    let mut seen = seen.lock().unwrap_or_else(PoisonError::into_inner);
    let clipboard = NSPasteboard::generalPasteboard();
    let count = clipboard.changeCount();
    if *seen == count {
        return None;
    }
    *seen = count;
    let has = |name: &str| {
        let types = clipboard.types();
        types.is_some_and(|t| t.iter().any(|t| t.to_string() == name))
    };
    if SECRET.iter().any(|name| has(name)) {
        return None;
    }
    copied(&clipboard)
}

fn copied(clipboard: &NSPasteboard) -> Option<Copied> {
    // SAFETY: the system's own names.
    let (file, text, png, tiff) = unsafe {
        (
            NSPasteboardTypeFileURL,
            NSPasteboardTypeString,
            NSPasteboardTypePNG,
            NSPasteboardTypeTIFF,
        )
    };
    let types = clipboard.types()?;
    let has = |name: &NSString| types.iter().any(|t| &*t == name);
    // Files say their names as text.
    if has(file) {
        return None;
    }
    if let Some(text) = clipboard.stringForType(text) {
        let text = text.to_string();
        return match text.len() {
            0 => None,
            1..=MOST => Some(Copied::Text(text)),
            _ => Some(Copied::TooLarge),
        };
    }
    let png = clipboard
        .dataForType(png)
        .or_else(|| to_png(&*clipboard.dataForType(tiff)?))?;
    Some(if png.len() > MOST_PICTURE {
        Copied::PictureTooLarge
    } else {
        Copied::Picture(png.to_vec())
    })
}

fn to_png(picture: &NSData) -> Option<Retained<NSData>> {
    let bitmap = NSBitmapImageRep::imageRepWithData(picture)?;
    // SAFETY: nothing is asked for that would have to be of some type.
    unsafe {
        bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }
}

impl Clipboard for System {
    fn put(&self, what: Put) {
        let what = match what {
            Put::Text(text) => Put::Text(text.replace("\r\n", "\n")),
            picture @ Put::Picture(_) => picture,
        };
        let _alone = in_use();
        autoreleasepool(|_| {
            let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
            let clipboard = NSPasteboard::generalPasteboard();
            // The same again would be news to whoever else listens, and go around
            // forever between two of them.
            let is_there = match (copied(&clipboard), &what) {
                (Some(Copied::Text(there)), Put::Text(new)) => there == *new,
                (Some(Copied::Picture(there)), Put::Picture(new)) => there == *new,
                _ => false,
            };
            if is_there {
                return;
            }
            clipboard.clearContents();
            // SAFETY: the system's own names.
            unsafe {
                match what {
                    Put::Text(text) => {
                        clipboard
                            .setString_forType(&NSString::from_str(&text), NSPasteboardTypeString);
                    }
                    Put::Picture(png) => {
                        let png = NSData::with_bytes(&png);
                        clipboard.setData_forType(Some(&png), NSPasteboardTypePNG);
                        // Some programs only know this one.
                        let image = NSImage::initWithData(NSImage::alloc(), &png);
                        let tiff = image.and_then(|i| i.TIFFRepresentation());
                        if tiff.is_some() {
                            clipboard.setData_forType(tiff.as_deref(), NSPasteboardTypeTIFF);
                        }
                    }
                }
            }
            *seen = clipboard.changeCount();
        });
    }

    fn read(&self) -> Result<Option<Copied>, Error> {
        let _alone = in_use();
        Ok(autoreleasepool(|_| {
            copied(&NSPasteboard::generalPasteboard())
        }))
    }
}

impl Drop for System {
    fn drop(&mut self) {
        self.over.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}
