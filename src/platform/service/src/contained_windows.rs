// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

#![allow(unsafe_code)]

use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString, c_void},
    fs::File,
    io::{self, PipeWriter},
    mem::{size_of, zeroed},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    ptr, thread,
    time::Duration,
};

use tokio::sync::watch;
use windows_sys::Win32::{
    Foundation::{HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation},
    System::{
        Console::HPCON,
        JobObjects::{
            CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
            QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
        },
        Threading::{
            CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
            DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess,
            INFINITE, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_JOB_LIST,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, STARTF_USESTDHANDLES,
            STARTUPINFOEXW, UpdateProcThreadAttribute, WaitForSingleObject,
        },
    },
};

use super::Program;

/// A process in a job object of its own, with everything it starts.
pub struct Started {
    job: OwnedHandle,
    /// Its exit code, once it has ended.
    ended: watch::Receiver<Option<i32>>,
    released: bool,
}

pub type Running = Started;

/// What a process reads and writes.
#[derive(Clone, Copy)]
enum Streams {
    Handles { input: HANDLE, output: HANDLE },
    Console(HPCON),
}

pub fn start(program: &Program, output: PipeWriter) -> io::Result<Running> {
    let input = File::open("NUL")?;
    let output = OwnedHandle::from(output);
    let (input, output) = (input.as_raw_handle(), output.as_raw_handle());
    for handle in [input, output] {
        // SAFETY: the handle is open: its owner is alive in this function.
        if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    // SAFETY: both handles stay open until this returns.
    unsafe { create(program, Streams::Handles { input, output }) }
}

/// Starts a program in a pseudo console.
///
/// # Safety
///
/// `console` must be one that is open until this returns.
pub unsafe fn start_in_console(program: &Program, console: HPCON) -> io::Result<Started> {
    // SAFETY: the caller keeps it open.
    unsafe { create(program, Streams::Console(console)) }
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

/// Quotes an argument the way programs take their command line apart.
fn quote(argument: &str, line: &mut String) {
    if !argument.is_empty() && !argument.contains([' ', '\t', '"']) {
        line.push_str(argument);
        return;
    }
    line.push('"');
    let mut backslashes = 0;
    for c in argument.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                line.extend(std::iter::repeat_n('\\', backslashes + 1));
                backslashes = 0;
            }
            _ => backslashes = 0,
        }
        line.push(c);
    }
    line.extend(std::iter::repeat_n('\\', backslashes));
    line.push('"');
}

fn command_line(program: &Program) -> String {
    let mut line = String::new();
    quote(&program.program.to_string_lossy(), &mut line);
    for argument in &program.arguments {
        line.push(' ');
        quote(argument, &mut line);
    }
    if !program.raw.is_empty() {
        line.push(' ');
        line.push_str(&program.raw);
    }
    line
}

/// This process's environment with some more, sorted, as Windows wants it.
fn environment(more: &[(String, String)]) -> Vec<u16> {
    let upper = |name: &OsStr| name.to_string_lossy().to_uppercase();
    let mut all: BTreeMap<String, (OsString, OsString)> = std::env::vars_os()
        .map(|(name, value)| (upper(&name), (name, value)))
        .collect();
    for (name, value) in more {
        all.insert(upper(name.as_ref()), (name.into(), value.into()));
    }
    let mut block = Vec::new();
    for (name, value) in all.values() {
        block.extend(name.encode_wide());
        block.push(u16::from(b'='));
        block.extend(value.encode_wide());
        block.push(0);
    }
    block.push(0);
    block
}

/// Settings for a new process that its start-up structure has no room for.
struct Attributes(Vec<usize>);

impl Attributes {
    fn new(count: u32) -> io::Result<Self> {
        let mut size = 0;
        // SAFETY: without a list this only writes how large it has to be.
        unsafe { InitializeProcThreadAttributeList(ptr::null_mut(), count, 0, &raw mut size) };
        let mut list = Self(vec![0; size.div_ceil(size_of::<usize>())]);
        // SAFETY: the list has at least `size` bytes, aligned for pointers.
        let ok =
            unsafe { InitializeProcThreadAttributeList(list.pointer(), count, 0, &raw mut size) };
        if ok == 0 {
            // Not initialized: must not be deleted.
            list.0.clear();
            return Err(io::Error::last_os_error());
        }
        Ok(list)
    }

    fn pointer(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.0.as_mut_ptr().cast()
    }

    /// # Safety
    ///
    /// `value` must point to `size` bytes that are what this attribute takes
    /// and stay where they are for as long as the list is used.
    unsafe fn set(&mut self, attribute: u32, value: *const c_void, size: usize) -> io::Result<()> {
        // SAFETY: the list is initialized; the caller vouches for the value.
        let ok = unsafe {
            UpdateProcThreadAttribute(
                self.pointer(),
                0,
                attribute as usize,
                value,
                size,
                ptr::null_mut(),
                ptr::null(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        if !self.0.is_empty() {
            // SAFETY: the list was initialized and is not used again.
            unsafe { DeleteProcThreadAttributeList(self.pointer()) };
        }
    }
}

/// # Safety
///
/// The handles in `streams` must be open until this returns.
unsafe fn create(program: &Program, streams: Streams) -> io::Result<Started> {
    let job = new_job()?;
    let jobs = [job.as_raw_handle()];
    let mut attributes = Attributes::new(2)?;
    // SAFETY: a list of job handles; `jobs` outlives the last use of
    // `attributes` below.
    unsafe {
        attributes.set(
            PROC_THREAD_ATTRIBUTE_JOB_LIST,
            jobs.as_ptr().cast(),
            size_of::<HANDLE>(),
        )?;
    }
    // SAFETY: all zeros is a valid value of this plain structure.
    let mut startup: STARTUPINFOEXW = unsafe { zeroed() };
    startup.StartupInfo.cb = u32::try_from(size_of::<STARTUPINFOEXW>()).unwrap_or(0);
    let mut flags = EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT;
    let handles;
    let mut inherit = 0;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    match streams {
        Streams::Handles { input, output } => {
            startup.StartupInfo.hStdInput = input;
            startup.StartupInfo.hStdOutput = output;
            startup.StartupInfo.hStdError = output;
            handles = [input, output];
            // SAFETY: a list of handles that may be inherited; `handles`
            // outlives the last use of `attributes` below.
            unsafe {
                attributes.set(
                    PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
                    handles.as_ptr().cast(),
                    size_of_val(&handles),
                )?;
            }
            inherit = 1;
            flags |= CREATE_NO_WINDOW;
        }
        // Without handles of its own it takes the console's, and not those
        // this process has.
        Streams::Console(console) => {
            // SAFETY: this attribute is the console's handle itself, not a
            // pointer to it, and the caller keeps it open.
            unsafe {
                attributes.set(
                    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
                    console as *const c_void,
                    size_of::<HPCON>(),
                )?;
            }
        }
    }
    startup.lpAttributeList = attributes.pointer();

    let path = wide(program.program.as_os_str());
    let mut line = wide(command_line(program).as_ref());
    let environment = environment(&program.environment);
    let directory = wide(program.directory.as_os_str());
    // SAFETY: all zeros is a valid value of this plain structure.
    let mut process: PROCESS_INFORMATION = unsafe { zeroed() };
    // SAFETY: every string ends with a zero, the environment with two, and
    // all of them, the attributes and the handles live until this returns.
    // The command line is ours to be changed.
    let ok = unsafe {
        CreateProcessW(
            path.as_ptr(),
            line.as_mut_ptr(),
            ptr::null(),
            ptr::null(),
            inherit,
            flags,
            environment.as_ptr().cast(),
            directory.as_ptr(),
            (&raw const startup).cast(),
            &raw mut process,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: on success both are open handles that belong to this process,
    // and nothing else closes them.
    let (process, _thread) = unsafe {
        (
            OwnedHandle::from_raw_handle(process.hProcess),
            OwnedHandle::from_raw_handle(process.hThread),
        )
    };
    let (tell, ended) = watch::channel(None);
    let started = Started {
        job,
        ended,
        released: false,
    };
    thread::Builder::new()
        .name("process".into())
        .stack_size(64 << 10)
        .spawn(move || {
            tell.send_replace(Some(wait_for(&process)));
        })?;
    Ok(started)
}

/// Its exit code, once the process has ended.
fn wait_for(process: &OwnedHandle) -> i32 {
    let mut code = 0u32;
    // SAFETY: the handle is open, and `code` is a live variable of the type
    // the second call writes.
    unsafe {
        WaitForSingleObject(process.as_raw_handle(), INFINITE);
        GetExitCodeProcess(process.as_raw_handle(), &raw mut code);
    }
    code.cast_signed()
}

fn new_job() -> io::Result<OwnedHandle> {
    // SAFETY: neither a name nor security attributes are passed.
    let job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
    if job.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: an open handle that belongs to this process, and to nothing
    // else.
    let job = unsafe { OwnedHandle::from_raw_handle(job) };
    limit(&job, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE)?;
    Ok(job)
}

fn limit(job: &OwnedHandle, flags: u32) -> io::Result<()> {
    // SAFETY: all zeros is a valid value of this plain structure.
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
    limits.BasicLimitInformation.LimitFlags = flags;
    // SAFETY: the job is open, and the structure is the one this class of
    // information takes, with its size.
    let ok = unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            u32::try_from(size_of_val(&limits)).unwrap_or(0),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

impl Started {
    pub async fn wait(&mut self) -> io::Result<i32> {
        match self.ended.wait_for(Option::is_some).await {
            Ok(code) => Ok(code.unwrap_or(-1)),
            Err(_) => Err(io::Error::other("nobody waits for the process")),
        }
    }

    /// How many processes are left in the job.
    fn left(&self) -> u32 {
        // SAFETY: all zeros is a valid value of this plain structure.
        let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { zeroed() };
        // SAFETY: the job is open, and the structure is the one this class of
        // information fills, with its size.
        let ok = unsafe {
            QueryInformationJobObject(
                self.job.as_raw_handle(),
                JobObjectBasicAccountingInformation,
                (&raw mut info).cast(),
                u32::try_from(size_of_val(&info)).unwrap_or(0),
                ptr::null_mut(),
            )
        };
        if ok == 0 { 0 } else { info.ActiveProcesses }
    }

    pub async fn end(&mut self) {
        if self.released {
            return;
        }
        // SAFETY: the job is open.
        unsafe { TerminateJobObject(self.job.as_raw_handle(), 1) };
        while self.left() > 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    pub fn release(&mut self) {
        // If this fails they end with the job, as if it had not been asked.
        self.released = limit(&self.job, 0).is_ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_quoted_as_programs_read_them() {
        let line = |argument: &str| {
            let mut line = String::new();
            quote(argument, &mut line);
            line
        };
        for (argument, quoted) in [
            ("plain", "plain"),
            ("", "\"\""),
            ("a b", "\"a b\""),
            (r#"a"b"#, r#""a\"b""#),
            (r"c:\a b\", r#""c:\a b\\""#),
            (r#"\" x"#, r#""\\\" x""#),
        ] {
            assert_eq!(line(argument), quoted);
        }
    }
}
