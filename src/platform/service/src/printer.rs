// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A printer whose pages become files: Windows' own PDF printing, set up on a
//! port that is a file. Windows knows it from all sessions and also after a
//! restart, so whoever adds it has to take it away again.

#![allow(unsafe_code)]

use std::{
    fs, io,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    thread,
    time::{Duration, Instant},
};

use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_ALREADY_EXISTS, ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_PRINTER_NAME, LocalFree,
        },
        Graphics::Printing::{
            AddPrinterW, ClosePrinter, DRIVER_INFO_1W, DeletePrinter, EnumJobsW, EnumPortsW,
            EnumPrinterDriversW, GetPrinterW, JOB_CONTROL_DELETE, JOB_INFO_1W, JOB_STATUS_COMPLETE,
            JOB_STATUS_PRINTED, JOB_STATUS_PRINTING, OpenPrinterW, PORT_INFO_1W,
            PRINTER_ACCESS_RIGHTS, PRINTER_ALL_ACCESS, PRINTER_ATTRIBUTE_KEEPPRINTEDJOBS,
            PRINTER_CONTROL_PAUSE, PRINTER_CONTROL_PURGE, PRINTER_DEFAULTSW, PRINTER_HANDLE,
            PRINTER_INFO_2W, SERVER_ACCESS_ADMINISTER, SetJobW, SetPrinterW, XcvDataW,
        },
        Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
            },
            SECURITY_ATTRIBUTES,
        },
        Storage::FileSystem::CreateDirectoryW,
    },
    core::PCWSTR,
    w,
};

/// As people find it among the device's printers.
pub const NAME: &str = "Outpost Remote Printer";
const DRIVER: &str = "Microsoft Print To PDF";
/// Where the port writes each job, in its folder.
const PAGES: &str = "pages.pdf";
/// Who may do what in the folder: the system all, and administrators, who
/// remove the agent, with the folder but not with what is in it. Whoever
/// prints has the port make a file there with their rights, and may do nothing
/// with one that is there, so that no job writes over the one before.
const RIGHTS: PCWSTR = w!("D:P(A;OICI;FA;;;SY)(A;;FA;;;BA)(A;;0x100196;;;AU)");
/// Without a file for so long after it was printed, a job has none.
const LATE: Duration = Duration::from_secs(15);
/// What is being printed gets so long to end when the printer is taken away. A
/// job that was refused is tried again after ten seconds.
const FINISHES: Duration = Duration::from_secs(12);
/// And Windows so long to take away the printer.
const PATIENCE: Duration = Duration::from_secs(8);
/// More than a printer's settings take, in bytes.
const SETTINGS: usize = 65536;
const AGAIN: Duration = Duration::from_millis(250);

/// Something that was printed, as a PDF that is whoever's asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    /// What it was called by who printed it.
    pub name: String,
    pub pages: u32,
    pub file: PathBuf,
}

fn wide(text: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

/// A text of Windows'.
///
/// # Safety
///
/// It is null, or ends with a zero.
unsafe fn text(at: *const u16) -> String {
    if at.is_null() {
        return String::new();
    }
    // SAFETY: as the caller says, there is a zero to stop at.
    unsafe {
        let length = (0..).take_while(|i| *at.add(*i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(at, length))
    }
}

/// Asks for a list the way printing gives them: first how large it is. The
/// list is in memory as strict as any structure in it needs.
fn list(
    mut ask: impl FnMut(*mut u8, u32, *mut u32, *mut u32) -> i32,
) -> io::Result<(Vec<u64>, usize)> {
    let mut room: Vec<u64> = Vec::new();
    loop {
        let (mut needed, mut count) = (0, 0);
        let bytes = u32::try_from(room.len() * 8).unwrap_or(0);
        if ask(
            room.as_mut_ptr().cast(),
            bytes,
            &raw mut needed,
            &raw mut count,
        ) != 0
        {
            return Ok((room, count as usize));
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER.cast_signed()) {
            return Err(error);
        }
        // There may be more the next time.
        room = vec![0; (needed as usize).div_ceil(8) + 64];
    }
}

/// Why this device cannot have the printer, for people.
pub fn can_print() -> Result<(), String> {
    let found = list(|to, size, needed, count| {
        // SAFETY: the buffer is as large as is said, and the others are live.
        unsafe { EnumPrinterDriversW(null(), null(), 1, to, size, needed, count) }
    });
    let (room, count) =
        found.map_err(|_| "The device's print spooler is not running.".to_owned())?;
    let has = (0..count).any(|i| {
        // SAFETY: Windows says that so many are there, one after the other,
        // and their texts are in the same buffer, which is live.
        unsafe { text((*room.as_ptr().cast::<DRIVER_INFO_1W>().add(i)).pName) == DRIVER }
    });
    has.then_some(())
        .ok_or_else(|| "Needs Microsoft Print to PDF, which this device does not have.".into())
}

/// A printer, or what looks after its ports, open.
struct Open(PRINTER_HANDLE);

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: it was opened, and is closed once.
        unsafe { ClosePrinter(self.0) };
    }
}

impl Open {
    fn by(name: &str, access: PRINTER_ACCESS_RIGHTS) -> io::Result<Self> {
        let (name, mut handle) = (wide(name), PRINTER_HANDLE::default());
        let defaults = PRINTER_DEFAULTSW {
            DesiredAccess: access,
            ..PRINTER_DEFAULTSW::default()
        };
        // SAFETY: the name ends with a zero, and all are live.
        if unsafe { OpenPrinterW(name.as_ptr(), &raw mut handle, &raw const defaults) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(handle))
    }

    /// The printer; `None` if there is none.
    fn ours() -> io::Result<Option<Self>> {
        match Self::by(NAME, PRINTER_ALL_ACCESS) {
            Ok(open) => Ok(Some(open)),
            Err(e) if e.raw_os_error() == Some(ERROR_INVALID_PRINTER_NAME.cast_signed()) => {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    fn set_job(&self, job: u32, command: u32) -> io::Result<()> {
        // SAFETY: a printer that is open, and numbers.
        if unsafe { SetJobW(self.0, job, 0, null(), command) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Its jobs, in order: number, what it is called, pages and state.
    fn jobs(&self) -> io::Result<Vec<(u32, String, u32, u32)>> {
        let (room, count) = list(|to, size, needed, count| {
            // SAFETY: as in `can_print`.
            unsafe { EnumJobsW(self.0, 0, 1000, 1, to, size, needed, count) }
        })?;
        let job = |i| {
            // SAFETY: as in `can_print`.
            unsafe {
                let job = &*room.as_ptr().cast::<JOB_INFO_1W>().add(i);
                let pages = job.TotalPages.max(job.PagesPrinted);
                (job.JobId, text(job.pDocument), pages, job.Status)
            }
        };
        Ok((0..count).map(job).collect())
    }
}

/// Adds a port that is a file, or takes it away.
fn port(what: PCWSTR, name: &str) -> io::Result<()> {
    let monitor = Open::by(",XcvMonitor Local Port", SERVER_ACCESS_ADMINISTER)?;
    let name = wide(name);
    let bytes = u32::try_from(name.len() * 2).unwrap_or(0);
    let (mut needed, mut status) = (0, 0);
    // SAFETY: the name is as long as is said and ends with a zero, nothing is
    // to be written but the two live numbers.
    let ok = unsafe {
        XcvDataW(
            monitor.0.Value as _,
            what,
            name.as_ptr().cast(),
            bytes,
            null_mut(),
            0,
            &raw mut needed,
            &raw mut status,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    match status {
        0 => Ok(()),
        e => Err(io::Error::from_raw_os_error(e.cast_signed())),
    }
}

fn has_port(name: &str) -> io::Result<bool> {
    let (room, count) = list(|to, size, needed, count| {
        // SAFETY: as in `can_print`.
        unsafe { EnumPortsW(null(), 1, to, size, needed, count) }
    })?;
    Ok((0..count).any(|i| {
        // SAFETY: as in `can_print`.
        let port = unsafe { text((*room.as_ptr().cast::<PORT_INFO_1W>().add(i)).pName) };
        port.eq_ignore_ascii_case(name)
    }))
}

/// The folder, with nobody in it but whom [`RIGHTS`] says.
fn make(folder: &Path) -> io::Result<()> {
    let folder = wide(folder);
    let mut rights = SECURITY_ATTRIBUTES {
        nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).unwrap_or(0),
        ..SECURITY_ATTRIBUTES::default()
    };
    // SAFETY: the texts end with a zero; what Windows makes of the rights is
    // used while it is there, and given back once.
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            RIGHTS,
            SDDL_REVISION_1,
            &raw mut rights.lpSecurityDescriptor,
            null_mut(),
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let made = CreateDirectoryW(folder.as_ptr(), &raw const rights);
        let error = io::Error::last_os_error();
        LocalFree(rights.lpSecurityDescriptor);
        if made == 0 { Err(error) } else { Ok(()) }
    }
}

/// The printer, for as long as this is there.
pub struct Printer {
    folder: PathBuf,
    /// How many jobs there were.
    taken: u32,
    /// The job whose file is not there yet, and since when.
    late: Option<(u32, Instant)>,
}

impl Printer {
    /// Adds it. Its files are in this folder, which is made for it, and taken
    /// away with it.
    pub fn add(folder: &Path) -> io::Result<Self> {
        remove(folder)?;
        make(folder)?;
        // From here on it takes away what there is of it.
        let this = Self {
            folder: folder.to_owned(),
            taken: 0,
            late: None,
        };
        let file = this.pages();
        match port(w!("AddPort"), &file.to_string_lossy()) {
            Err(e) if e.raw_os_error() != Some(ERROR_ALREADY_EXISTS.cast_signed()) => {
                return Err(e);
            }
            _ => {}
        }
        let (mut name, mut port, mut driver) = (wide(NAME), wide(&file), wide(DRIVER));
        let (mut processor, mut kind) = (wide("winprint"), wide("RAW"));
        let mut comment = wide("Prints at the technician who is connected with Outpost.");
        let printer = PRINTER_INFO_2W {
            pPrinterName: name.as_mut_ptr(),
            pPortName: port.as_mut_ptr(),
            pDriverName: driver.as_mut_ptr(),
            pComment: comment.as_mut_ptr(),
            pPrintProcessor: processor.as_mut_ptr(),
            pDatatype: kind.as_mut_ptr(),
            // Each stays in the list until it was taken.
            Attributes: PRINTER_ATTRIBUTE_KEEPPRINTEDJOBS,
            ..PRINTER_INFO_2W::default()
        };
        // SAFETY: the structure and its texts are live, and each of them ends
        // with a zero.
        let made = unsafe { AddPrinterW(null(), 2, (&raw const printer).cast()) };
        if made.is_null() {
            return Err(io::Error::last_os_error());
        }
        drop(Open(PRINTER_HANDLE { Value: made as _ }));
        Ok(this)
    }

    fn pages(&self) -> PathBuf {
        self.folder.join(PAGES)
    }

    /// What was printed since this was asked last, to be asked some times a
    /// second. A job that began before the one before was taken is refused by
    /// the folder: Windows tries it again by itself, every ten seconds. An
    /// error means that the printer is gone.
    pub fn look(&mut self) -> io::Result<Option<Job>> {
        let printer = Open::ours()?.ok_or(io::ErrorKind::NotFound)?;
        let pages = self.pages();
        for (id, name, count, state) in printer.jobs()? {
            if state & (JOB_STATUS_PRINTED | JOB_STATUS_COMPLETE) != 0 {
                let file = self.folder.join(format!("{}.pdf", self.taken + 1));
                match fs::rename(&pages, &file) {
                    Ok(()) => self.taken += 1,
                    // Windows says so a little before the file is there.
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        let (_, since) = match self.late {
                            Some(late) if late.0 == id => late,
                            _ => *self.late.insert((id, Instant::now())),
                        };
                        if since.elapsed() < LATE {
                            return Ok(None);
                        }
                        // Nothing came of it.
                        printer.set_job(id, JOB_CONTROL_DELETE)?;
                        continue;
                    }
                    // Whoever writes it has not closed it yet.
                    Err(_) => return Ok(None),
                }
                printer.set_job(id, JOB_CONTROL_DELETE)?;
                return Ok(Some(Job {
                    name,
                    pages: count,
                    file,
                }));
            }
        }
        Ok(None)
    }
}

impl Drop for Printer {
    fn drop(&mut self) {
        // Whoever starts next tries again.
        let _ = remove(&self.folder);
    }
}

/// Whether nothing is being printed any more. What waits is dropped.
fn is_still(folder: &Path) -> io::Result<bool> {
    let Some(printer) = Open::ours()? else {
        return Ok(true);
    };
    // SAFETY: a printer that is open, and numbers.
    unsafe { SetPrinterW(printer.0, 0, null(), PRINTER_CONTROL_PAUSE) };
    // One that was refused because of it goes through now.
    let _ = fs::remove_file(folder.join(PAGES));
    let mut still = true;
    for (id, _, _, state) in printer.jobs()? {
        let printed = state & (JOB_STATUS_PRINTED | JOB_STATUS_COMPLETE) != 0;
        if state & JOB_STATUS_PRINTING != 0 && !printed {
            still = false;
        } else {
            let _ = printer.set_job(id, JOB_CONTROL_DELETE);
        }
    }
    Ok(still)
}

/// Has the printer print where its driver does by itself, so that it holds our
/// port no more.
fn let_go(printer: &Open) -> io::Result<()> {
    let mut elsewhere = wide("PORTPROMPT:");
    let (mut room, mut needed) = (vec![0_u64; SETTINGS / 8], 0);
    let at = room.as_mut_ptr().cast::<u8>();
    // SAFETY: the buffer is as large as is said, Windows puts the structure at
    // its beginning, and the texts it points to are in it or live.
    unsafe {
        if GetPrinterW(printer.0, 2, at, SETTINGS as u32, &raw mut needed) == 0 {
            return Err(io::Error::last_os_error());
        }
        let settings = &mut *at.cast::<PRINTER_INFO_2W>();
        settings.pPortName = elsewhere.as_mut_ptr();
        // They stay as they are.
        settings.pSecurityDescriptor = null_mut();
        if SetPrinterW(printer.0, 2, at, 0) == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// One try at taking away what there is. With `insist`, the printer goes even
/// if its port does not.
fn try_remove(folder: &Path, port_name: &str, insist: bool) -> io::Result<()> {
    if let Some(printer) = Open::ours()? {
        if has_port(port_name)? {
            // Windows Server 2022 keeps the port of a printer that is gone, if
            // anything was ever printed there.
            let gone = let_go(&printer).and_then(|()| port(w!("DeletePort"), port_name));
            if !insist {
                gone?;
            }
        }
        // SAFETY: a printer that is open, and numbers.
        unsafe {
            SetPrinterW(printer.0, 0, null(), PRINTER_CONTROL_PURGE);
            if DeletePrinter(printer.0) == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        // Windows only remembers it while there is a job.
        drop(printer);
        if Open::ours()?.is_some() {
            return Err(io::ErrorKind::ResourceBusy.into());
        }
    }
    if has_port(port_name)? {
        port(w!("DeletePort"), port_name)?;
    }
    match fs::remove_dir_all(folder) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Takes the printer away with all it left in its folder, if it is there. What
/// is being printed right now may end first.
pub fn remove(folder: &Path) -> io::Result<()> {
    if !folder.exists() && !matches!(Open::ours(), Ok(Some(_))) {
        // The folder is there before the printer, and longer. Without a
        // spooler nothing else can be said.
        return Ok(());
    }
    let port_name = folder.join(PAGES).to_string_lossy().into_owned();
    let since = Instant::now();
    while since.elapsed() < FINISHES && matches!(is_still(folder), Ok(false)) {
        thread::sleep(AGAIN);
    }
    let since = Instant::now();
    loop {
        let insist = since.elapsed() > PATIENCE / 2;
        match try_remove(folder, &port_name, insist) {
            Err(_) if since.elapsed() < PATIENCE => thread::sleep(AGAIN),
            done => return done,
        }
    }
}
