// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Printing a PDF on this computer: Windows' own dialog, and Windows' own
//! drawing of the pages.

use capture::Bitmap;
use windows::{
    Data::Pdf::{PdfDocument, PdfPageRenderOptions},
    Storage::Streams::{DataReader, DataWriter, InMemoryRandomAccessStream},
    Win32::{
        Foundation::{GlobalFree, HGLOBAL, HWND},
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, DEVMODEW, DIB_RGB_COLORS, DM_ORIENTATION,
            DMORIENT_LANDSCAPE, DMORIENT_PORTRAIT, DeleteDC, GetDeviceCaps, HALFTONE, HDC, HORZRES,
            LOGPIXELSX, ResetDCW, SRCCOPY, SetBrushOrgEx, SetStretchBltMode, StretchDIBits,
            VERTRES,
        },
        Storage::Xps::{AbortDoc, DOCINFOW, EndDoc, EndPage, StartDocW, StartPage},
        System::{
            Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
            Memory::{GlobalLock, GlobalUnlock},
        },
        UI::Controls::Dialogs::{
            PD_NOCURRENTPAGE, PD_NOSELECTION, PD_PAGENUMS, PD_RESULT_PRINT, PD_RETURNDC,
            PD_USEDEVMODECOPIESANDCOLLATE, PRINTDLGEXW, PRINTPAGERANGE, PrintDlgExW,
            START_PAGE_GENERAL,
        },
    },
    core::HSTRING,
};

use crate::Error;

/// Finer than this nobody sees, and it takes memory.
const FINE: i32 = 300;
/// As many parts of a document may be chosen.
const RANGES: usize = 16;

fn failed(what: &str) -> impl FnOnce(windows::core::Error) -> Error {
    move |e| Error(format!("{what}: {}", e.message()))
}

/// Pages, to be drawn.
pub struct Pages(PdfDocument);

impl Pages {
    pub fn read(pdf: &[u8]) -> Result<Self, Error> {
        let read = || {
            let stream = InMemoryRandomAccessStream::new()?;
            let writer = DataWriter::CreateDataWriter(&stream)?;
            writer.WriteBytes(pdf)?;
            writer.StoreAsync()?.join()?;
            writer.DetachStream()?;
            stream.Seek(0)?;
            PdfDocument::LoadFromStreamAsync(&stream)?.join()
        };
        read().map(Self).map_err(failed("the pages cannot be read"))
    }

    pub fn count(&self) -> u32 {
        self.0.PageCount().unwrap_or(0)
    }

    /// Whether a page is wider than it is high.
    fn is_wide(&self, page: u32) -> bool {
        let size = self.0.GetPage(page).and_then(|p| p.Size());
        size.is_ok_and(|s| s.Width > s.Height)
    }

    /// A page, as large as fits into this many pixels.
    pub fn draw(&self, page: u32, width: u32, height: u32) -> Result<Bitmap, Error> {
        let png = || {
            let page = self.0.GetPage(page)?;
            let size = page.Size()?;
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                clippy::cast_precision_loss
            )]
            let wide = {
                let by_height = height as f32 * size.Width / size.Height.max(1.0);
                (width as f32).min(by_height).max(1.0) as u32
            };
            let options = PdfPageRenderOptions::new()?;
            options.SetDestinationWidth(wide)?;
            let stream = InMemoryRandomAccessStream::new()?;
            page.RenderWithOptionsToStreamAsync(&stream, &options)?
                .join()?;
            let length = u32::try_from(stream.Size()?).unwrap_or(0);
            let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
            reader.LoadAsync(length)?.join()?;
            let mut png = vec![0; length as usize];
            reader.ReadBytes(&mut png)?;
            Ok(png)
        };
        let png = png().map_err(failed("a page cannot be drawn"))?;
        Bitmap::from_png(&png).map_err(|e| Error(e.to_string()))
    }
}

/// COM on this thread, for the dialog.
struct Apartment;

impl Apartment {
    fn enter() -> Result<Self, Error> {
        // SAFETY: this thread is ours, and leaves it once.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
            .ok()
            .map(|()| Self)
            .map_err(failed("the dialog"))
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: it was entered by this thread.
        unsafe { CoUninitialize() };
    }
}

/// What somebody chose in the dialog.
struct Chosen {
    to: HDC,
    mode: HGLOBAL,
    names: HGLOBAL,
    /// First and last pages, from 1.
    ranges: Vec<(u32, u32)>,
}

impl Drop for Chosen {
    fn drop(&mut self) {
        // SAFETY: the dialog has left all of them to us, and each is given
        // back once.
        unsafe {
            let _ = DeleteDC(self.to);
            for memory in [self.mode, self.names] {
                if !memory.is_invalid() {
                    let _ = GlobalFree(Some(memory));
                }
            }
        }
    }
}

/// Asks where and how; `None` if somebody changed their mind.
fn ask(owner: isize, count: u32) -> Result<Option<Chosen>, Error> {
    let mut ranges = [PRINTPAGERANGE {
        nFromPage: 1,
        nToPage: count,
    }; RANGES];
    let mut dialog = PRINTDLGEXW {
        lStructSize: u32::try_from(size_of::<PRINTDLGEXW>()).unwrap_or(0),
        hwndOwner: HWND(owner as *mut _),
        Flags: PD_RETURNDC | PD_USEDEVMODECOPIESANDCOLLATE | PD_NOSELECTION | PD_NOCURRENTPAGE,
        nPageRanges: 1,
        nMaxPageRanges: RANGES as u32,
        lpPageRanges: ranges.as_mut_ptr(),
        nMinPage: 1,
        nMaxPage: count,
        nCopies: 1,
        nStartPage: START_PAGE_GENERAL,
        ..PRINTDLGEXW::default()
    };
    // SAFETY: the structure and the ranges it points to are live.
    unsafe { PrintDlgExW(&raw mut dialog) }.map_err(failed("the dialog"))?;
    let some = (dialog.nPageRanges as usize).min(RANGES);
    let mut chosen = Chosen {
        to: dialog.hDC,
        mode: dialog.hDevMode,
        names: dialog.hDevNames,
        ranges: vec![(1, count)],
    };
    if dialog.Flags.contains(PD_PAGENUMS) {
        let of = |r: &PRINTPAGERANGE| (r.nFromPage.max(1), r.nToPage.min(count));
        chosen.ranges = ranges[..some].iter().map(of).collect();
    }
    Ok((dialog.dwResultAction == PD_RESULT_PRINT).then_some(chosen))
}

/// Has the next page lie as it should.
fn turn(chosen: &Chosen, wide: bool) {
    // SAFETY: the memory is the dialog's, which is a DEVMODEW, locked while it
    // is used; the printer is the one it was chosen for.
    unsafe {
        let mode = GlobalLock(chosen.mode).cast::<DEVMODEW>();
        if mode.is_null() {
            return;
        }
        let way = if wide {
            DMORIENT_LANDSCAPE
        } else {
            DMORIENT_PORTRAIT
        };
        (*mode).dmFields |= DM_ORIENTATION;
        (*mode).Anonymous1.Anonymous1.dmOrientation = i16::try_from(way).unwrap_or(1);
        // A printer that cannot is as it was.
        let _ = ResetDCW(chosen.to, mode);
        let _ = GlobalUnlock(chosen.mode);
    }
}

/// Puts a picture in the middle of a page this large.
fn put(to: HDC, picture: &Bitmap, room: (i32, i32)) -> bool {
    let side = |v: u32| i32::try_from(v).unwrap_or(1).max(1);
    let (w, h) = (side(picture.width), side(picture.height));
    let scale = (f64::from(room.0) / f64::from(w)).min(f64::from(room.1) / f64::from(h));
    #[allow(clippy::cast_possible_truncation)]
    let (width, height) = ((f64::from(w) * scale) as i32, (f64::from(h) * scale) as i32);
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: u32::try_from(size_of::<BITMAPINFOHEADER>()).unwrap_or(0),
            biWidth: w,
            // From the top.
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..BITMAPINFOHEADER::default()
        },
        ..BITMAPINFO::default()
    };
    // SAFETY: a picture has all the rows it says, as it was just unpacked, and
    // the structure is live.
    unsafe {
        SetStretchBltMode(to, HALFTONE);
        let _ = SetBrushOrgEx(to, 0, 0, None);
        StretchDIBits(
            to,
            (room.0 - width) / 2,
            (room.1 - height) / 2,
            width,
            height,
            0,
            0,
            w,
            h,
            Some(picture.data.as_ptr().cast()),
            &raw const info,
            DIB_RGB_COLORS,
            SRCCOPY,
        ) != 0
    }
}

fn each(pages: &Pages, chosen: &Chosen) -> Result<(), Error> {
    let went_wrong = || Error("the printer does not take it".into());
    for page in chosen.ranges.iter().flat_map(|(from, to)| *from..=*to) {
        turn(chosen, pages.is_wide(page - 1));
        // SAFETY: plain calls on a printer that is there.
        let (width, height, dots) = unsafe {
            let of = |what| GetDeviceCaps(Some(chosen.to), what).max(1);
            (of(HORZRES), of(VERTRES), of(LOGPIXELSX))
        };
        let fine =
            |v: i32| u32::try_from(i64::from(v) * i64::from(dots.min(FINE)) / i64::from(dots));
        let picture = pages.draw(
            page - 1,
            fine(width).unwrap_or(1),
            fine(height).unwrap_or(1),
        )?;
        // SAFETY: as above; a page that was begun is ended, or all is given
        // up by who called.
        unsafe {
            if StartPage(chosen.to) <= 0
                || !put(chosen.to, &picture, (width, height))
                || EndPage(chosen.to) <= 0
            {
                return Err(went_wrong());
            }
        }
    }
    Ok(())
}

/// Asks where to print these pages and prints them, on a thread that has
/// nothing else to do. Whether they were: somebody may change their mind.
pub fn print(pdf: &[u8], name: &str, owner: isize) -> Result<bool, Error> {
    let _apartment = Apartment::enter()?;
    let pages = Pages::read(pdf)?;
    let Some(chosen) = ask(owner, pages.count())? else {
        return Ok(false);
    };
    let name = HSTRING::from(name);
    let about = DOCINFOW {
        cbSize: i32::try_from(size_of::<DOCINFOW>()).unwrap_or(0),
        lpszDocName: windows::core::PCWSTR(name.as_ptr()),
        ..DOCINFOW::default()
    };
    // SAFETY: the structure and the name it points to are live.
    if unsafe { StartDocW(chosen.to, &raw const about) } <= 0 {
        // Where a file is asked for, somebody may change their mind as well.
        return Ok(false);
    }
    let done = each(&pages, &chosen);
    // SAFETY: a document was begun, and is ended or given up once.
    unsafe {
        if done.is_ok() {
            EndDoc(chosen.to);
        } else {
            AbortDoc(chosen.to);
        }
    }
    done.map(|()| true)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// Two pages, one upright and one not, each with a black square at the
    /// bottom left.
    fn pdf() -> Vec<u8> {
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let square = "0 0 0 rg 0 0 100 100 re f";
        let page = |w, h| {
            format!(
                "<</Type/Page/Parent 2 0 R/MediaBox[0 0 {w} {h}]/Contents 5 0 R/Resources<<>>>>"
            )
        };
        let objects = [
            "<</Type/Catalog/Pages 2 0 R>>".to_owned(),
            "<</Type/Pages/Kids[3 0 R 4 0 R]/Count 2>>".to_owned(),
            page(200, 400),
            page(400, 200),
            format!("<</Length {}>>\nstream\n{square}\nendstream", square.len()),
        ];
        let mut at = Vec::new();
        for (i, object) in (1..).zip(&objects) {
            at.push(pdf.len());
            pdf.extend(format!("{i} 0 obj\n{object}\nendobj\n").bytes());
        }
        let table = pdf.len();
        pdf.extend(b"xref\n0 6\n0000000000 65535 f \n");
        for at in at {
            pdf.extend(format!("{at:010} 00000 n \n").bytes());
        }
        let end = format!("trailer\n<</Size 6/Root 1 0 R>>\nstartxref\n{table}\n%%EOF\n");
        pdf.extend(end.bytes());
        pdf
    }

    #[test]
    fn pages_are_drawn_as_large_as_fits() {
        let pages = Pages::read(&pdf()).unwrap();
        assert_eq!(pages.count(), 2);
        assert!(!pages.is_wide(0) && pages.is_wide(1));
        for (page, size) in [(0, (200, 400)), (1, (400, 200))] {
            let drawn = pages.draw(page, 400, 400).unwrap();
            assert_eq!((drawn.width, drawn.height), size);
            let at = |x: u32, y: u32| drawn.data[((y * drawn.width + x) * 4) as usize];
            assert_eq!((at(5, drawn.height - 5), at(drawn.width - 5, 5)), (0, 255));
        }
        assert!(Pages::read(b"nothing").is_err());
    }
}
