// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Printing a PDF on this computer, in macOS' own dialog.

#![allow(unsafe_code)]

use dispatch2::run_on_main;
use objc2::AnyThread;
use objc2_app_kit::NSPrintInfo;
use objc2_foundation::{NSData, NSString};
use objc2_pdf_kit::{PDFDocument, PDFPrintScalingMode};

use crate::Error;

/// Prints it, unless somebody changes their mind: then false.
pub fn print(pdf: &[u8], name: &str, _window: isize) -> Result<bool, Error> {
    let what = |what: &str| Error(what.into());
    run_on_main(|main| {
        let data = NSData::with_bytes(pdf);
        // SAFETY: data, whatever is in it: it says if that is no PDF.
        let pages = unsafe { PDFDocument::initWithData(PDFDocument::alloc(), &data) };
        let pages = pages.ok_or_else(|| what("the pages cannot be read"))?;
        let info = NSPrintInfo::sharedPrintInfo();
        // SAFETY: live objects, on the thread that dialogs belong to.
        let job = unsafe {
            pages.printOperationForPrintInfo_scalingMode_autoRotate(
                Some(&info),
                PDFPrintScalingMode::PageScaleDownToFit,
                true,
                main,
            )
        };
        let job = job.ok_or_else(|| what("macOS does not print it"))?;
        job.setJobTitle(Some(&NSString::from_str(name)));
        job.setShowsPrintPanel(true);
        job.setShowsProgressPanel(true);
        Ok(job.runOperation())
    })
}
