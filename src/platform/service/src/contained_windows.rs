// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

#![allow(unsafe_code)]

use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString, c_void},
    fs::{File, OpenOptions},
    io::{self, PipeReader, PipeWriter},
    mem::{size_of, zeroed},
    os::windows::{
        ffi::OsStrExt,
        io::{AsHandle, AsRawHandle, FromRawHandle, OwnedHandle},
    },
    ptr, thread,
    time::Duration,
};

use tokio::sync::watch;
use windows_sys::Win32::{
    Foundation::{HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation},
    Security::{
        DuplicateTokenEx, SecurityImpersonation, SetTokenInformation, TOKEN_ALL_ACCESS,
        TOKEN_DUPLICATE, TOKEN_QUERY, TokenPrimary, TokenSessionId, TokenUIAccess,
    },
    System::{
        Console::HPCON,
        Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock},
        JobObjects::{
            CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicAccountingInformation,
            JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
            TerminateJobObject,
        },
        RemoteDesktop::{ProcessIdToSessionId, WTSQueryUserToken},
        Threading::{
            CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessAsUserW, CreateProcessW,
            DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess,
            GetCurrentProcessId, GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList,
            LPPROC_THREAD_ATTRIBUTE_LIST, OpenProcessToken, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
            PROC_THREAD_ATTRIBUTE_JOB_LIST, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
            PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW, UpdateProcThreadAttribute,
            WaitForSingleObject,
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
    Handles {
        input: HANDLE,
        output: HANDLE,
        error: HANDLE,
    },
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
    let streams = Streams::Handles {
        input,
        output,
        error: output,
    };
    // SAFETY: both handles stay open until this returns.
    unsafe { create(program, streams, None) }
}

/// Starts a program that speaks through these, on the desktop of another
/// session of this system, with the rights this process has there. Only the
/// system account may do that, except in this process's own session.
pub fn start_in_session(
    program: &Program,
    session: u32,
    input: PipeReader,
    output: PipeWriter,
) -> io::Result<Started> {
    // What it has to say goes where ours goes.
    let error = io::stderr()
        .as_handle()
        .try_clone_to_owned()
        .or_else(|_| OpenOptions::new().write(true).open("NUL").map(Into::into))?;
    let (input, output) = (OwnedHandle::from(input), OwnedHandle::from(output));
    for handle in [&input, &output, &error] {
        inheritable(handle)?;
    }
    let token = if own_session()? == session {
        None
    } else {
        Some(token_for(session)?)
    };
    let streams = Streams::Handles {
        input: input.as_raw_handle(),
        output: output.as_raw_handle(),
        error: error.as_raw_handle(),
    };
    // SAFETY: the handles stay open until this returns.
    unsafe { create(program, streams, token.as_ref()) }
}

/// Starts a program that speaks through these, on the desktop of whoever is
/// signed in to a session, with their rights and environment and no others.
/// What it starts itself, such as a browser, is left alone when it ends.
/// Only the system account may do that, except in this process's own session.
pub fn start_as_person(
    program: &Program,
    session: u32,
    input: PipeReader,
    output: PipeWriter,
) -> io::Result<Started> {
    // Nothing of ours is open to it, such as the log.
    let error = OwnedHandle::from(OpenOptions::new().write(true).open("NUL")?);
    let (input, output) = (OwnedHandle::from(input), OwnedHandle::from(output));
    for handle in [&input, &output, &error] {
        inheritable(handle)?;
    }
    let person = person_of(session)?;
    let environment = environment_of(&person)?;
    let streams = Streams::Handles {
        input: input.as_raw_handle(),
        output: output.as_raw_handle(),
        error: error.as_raw_handle(),
    };
    // Its own account needs no right to start as another.
    let token = (own_session()? != session).then_some(&person);
    // SAFETY: the handles stay open until this returns.
    let started = unsafe { create_with(program, streams, token, environment) }?;
    limit(
        &started.job,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK,
    )?;
    Ok(started)
}

fn inheritable(handle: &OwnedHandle) -> io::Result<()> {
    // SAFETY: the handle is open: its owner is alive in this function.
    let set = unsafe {
        SetHandleInformation(
            handle.as_raw_handle(),
            HANDLE_FLAG_INHERIT,
            HANDLE_FLAG_INHERIT,
        )
    };
    if set == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The token of whoever is signed in to a session. In this process's own
/// session it is this process's, if Windows does not tell.
pub fn person_of(session: u32) -> io::Result<OwnedHandle> {
    let mut token = ptr::null_mut();
    // SAFETY: the out-pointer is to a live variable of the type it writes.
    if unsafe { WTSQueryUserToken(session, &raw mut token) } == 0 {
        let error = io::Error::last_os_error();
        if own_session()? != session {
            return Err(error);
        }
        // SAFETY: the pseudo handle needs no closing, and the out-pointer is
        // to a live variable of the type the call writes.
        let ok = unsafe {
            OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_QUERY | TOKEN_DUPLICATE,
                &raw mut token,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    // SAFETY: on success the token is ours to close, which this does once.
    Ok(unsafe { OwnedHandle::from_raw_handle(token) })
}

/// The environment a person's programs have, as Windows wants it.
fn environment_of(person: &OwnedHandle) -> io::Result<Vec<u16>> {
    let mut block = ptr::null_mut();
    // SAFETY: the token is open, and the out-pointer is to a live variable.
    if unsafe { CreateEnvironmentBlock(&raw mut block, person.as_raw_handle(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let first = block.cast::<u16>();
    let mut all: Vec<u16> = Vec::new();
    loop {
        // SAFETY: on success these are texts, each with a 0 at its end, and
        // one more 0 after the last: this reads no further than that.
        let unit = unsafe { *first.add(all.len()) };
        if unit == 0 && all.last().is_none_or(|u| *u == 0) {
            break;
        }
        all.push(unit);
    }
    // SAFETY: it came from the call above, and is not used again.
    unsafe { DestroyEnvironmentBlock(block) };
    all.push(0);
    if all.len() == 1 {
        all.push(0);
    }
    Ok(all)
}

pub fn own_session() -> io::Result<u32> {
    let mut session = 0;
    // SAFETY: the first call only returns a number, and the out-pointer is to
    // a live variable of the type the second writes.
    let ok = unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &raw mut session) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(session)
}

/// This process's own token, moved to another session.
fn token_for(session: u32) -> io::Result<OwnedHandle> {
    let mut own = ptr::null_mut();
    // SAFETY: the pseudo handle needs no closing, and the out-pointer is to a
    // live variable of the type the call writes.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_DUPLICATE, &raw mut own) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: an open handle that belongs to nothing else.
    let own = unsafe { OwnedHandle::from_raw_handle(own) };
    let mut token = ptr::null_mut();
    // SAFETY: `own` is open; no attributes are passed; the out-pointer is to
    // a live variable of the type the call writes.
    let ok = unsafe {
        DuplicateTokenEx(
            own.as_raw_handle(),
            TOKEN_ALL_ACCESS,
            ptr::null(),
            SecurityImpersonation,
            TokenPrimary,
            &raw mut token,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: an open handle that belongs to nothing else.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    // SAFETY: the token is open, and this kind of information is one number.
    let ok = unsafe {
        SetTokenInformation(
            token.as_raw_handle(),
            TokenSessionId,
            (&raw const session).cast(),
            4,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // Its windows may be above all others, the Start menu's as well: what
    // covers the screen has to be. Only the system may give this, and
    // everything else works without.
    let above = 1u32;
    // SAFETY: as above.
    unsafe {
        SetTokenInformation(
            token.as_raw_handle(),
            TokenUIAccess,
            (&raw const above).cast(),
            4,
        )
    };
    Ok(token)
}

/// Starts a program in a pseudo console.
///
/// # Safety
///
/// `console` must be one that is open until this returns.
pub unsafe fn start_in_console(program: &Program, console: HPCON) -> io::Result<Started> {
    // SAFETY: the caller keeps it open.
    unsafe { create(program, Streams::Console(console), None) }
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
unsafe fn create(
    program: &Program,
    streams: Streams,
    token: Option<&OwnedHandle>,
) -> io::Result<Started> {
    let environment = environment(&program.environment);
    // SAFETY: the caller keeps them open.
    unsafe { create_with(program, streams, token, environment) }
}

/// The environment is in Windows' form, with two zeros at its end.
///
/// # Safety
///
/// As [`create`].
unsafe fn create_with(
    program: &Program,
    streams: Streams,
    token: Option<&OwnedHandle>,
    environment: Vec<u16>,
) -> io::Result<Started> {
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
        Streams::Handles {
            input,
            output,
            error,
        } => {
            startup.StartupInfo.hStdInput = input;
            startup.StartupInfo.hStdOutput = output;
            startup.StartupInfo.hStdError = error;
            handles = [input, output, error];
            // One that is there twice may be named once only.
            let count = if error == output { 2 } else { 3 };
            // SAFETY: a list of handles that may be inherited; `handles`
            // outlives the last use of `attributes` below.
            unsafe {
                attributes.set(
                    PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
                    handles.as_ptr().cast(),
                    count * size_of::<HANDLE>(),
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

    // Where people work, sign in and are asked for permission. The program
    // finds out which of these has the input.
    let mut desktop = wide(OsStr::new("winsta0\\default"));
    if token.is_some() {
        startup.StartupInfo.lpDesktop = desktop.as_mut_ptr();
    }
    let path = wide(program.program.as_os_str());
    let mut line = wide(command_line(program).as_ref());
    let directory = wide(program.directory.as_os_str());
    // SAFETY: all zeros is a valid value of this plain structure.
    let mut process: PROCESS_INFORMATION = unsafe { zeroed() };
    // SAFETY: every string ends with a zero, the environment with two, and
    // all of them, the attributes and the handles live until this returns.
    // The command line is ours to be changed.
    let ok = unsafe {
        match token {
            Some(token) => CreateProcessAsUserW(
                token.as_raw_handle(),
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
            ),
            None => CreateProcessW(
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
            ),
        }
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
