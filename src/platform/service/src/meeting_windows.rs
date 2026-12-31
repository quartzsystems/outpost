// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

#![allow(unsafe_code)]

use std::{
    ffi::c_void,
    io,
    os::windows::io::{AsRawHandle, OwnedHandle},
    pin::Pin,
    ptr,
    task::{Context, Poll},
};

use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::windows::named_pipe::{ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions},
};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            SDDL_REVISION_1,
        },
        GetTokenInformation, SECURITY_ATTRIBUTES, TOKEN_USER, TokenUser,
    },
};

use crate::contained::{own_session, person_of};

/// Either end of a pipe.
pub enum Stream {
    Server(NamedPipeServer),
    Client(NamedPipeClient),
}

macro_rules! either {
    ($self:ident, $s:ident => $do:expr) => {
        match $self.get_mut() {
            Stream::Server($s) => $do,
            Stream::Client($s) => $do,
        }
    };
}

impl AsyncRead for Stream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        either!(self, s => Pin::new(s).poll_read(cx, buf))
    }
}

impl AsyncWrite for Stream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        either!(self, s => Pin::new(s).poll_write(cx, buf))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        either!(self, s => Pin::new(s).poll_flush(cx))
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        either!(self, s => Pin::new(s).poll_shutdown(cx))
    }
}

fn place() -> io::Result<String> {
    Ok(format!(r"\\.\pipe\outpost-session-{}", own_session()?))
}

pub async fn connect() -> io::Result<Stream> {
    connect_at(&place()?).await
}

pub async fn connect_at(name: &str) -> io::Result<Stream> {
    ClientOptions::new().open(name).map(Stream::Client)
}

/// The account a token is of, as `S-1-…`.
fn account(token: &OwnedHandle) -> io::Result<String> {
    // Room for the structure and the longest account there is, aligned for it.
    let mut buffer = [0u64; 16];
    let mut size = 0;
    // SAFETY: the token is open, and the buffer is as large as is said.
    let ok = unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buffer.as_mut_ptr().cast(),
            u32::try_from(size_of_val(&buffer)).unwrap_or(0),
            &raw mut size,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut text: *mut u16 = ptr::null_mut();
    // SAFETY: on success the buffer begins with this structure, whose pointer
    // is into the same buffer; the out-pointer is to a live variable.
    let ok = unsafe {
        let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
        ConvertSidToStringSidW(user.User.Sid, &raw mut text)
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut units = Vec::new();
    // SAFETY: on success it is a text that ends with a 0, which is where this
    // stops.
    while let unit @ 1.. = unsafe { *text.add(units.len()) } {
        units.push(unit);
    }
    // SAFETY: it came from the call above, and is not used again.
    unsafe { LocalFree(text.cast()) };
    String::from_utf16(&units).map_err(io::Error::other)
}

/// Who may come to a pipe.
struct Allowed(*mut c_void);

// SAFETY: a block of memory that nobody changes and that belongs to no thread.
unsafe impl Send for Allowed {}

impl Allowed {
    /// The system, and whoever is signed in to this process's session.
    fn new() -> io::Result<Self> {
        let person = account(&person_of(own_session()?)?)?;
        let rules: Vec<u16> = format!("D:P(A;;GA;;;SY)(A;;GRGW;;;{person})\0")
            .encode_utf16()
            .collect();
        let mut made = ptr::null_mut();
        // SAFETY: the text ends with a 0 and outlives the call; the
        // out-pointer is to a live variable, and how large it is, is not asked.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                rules.as_ptr(),
                SDDL_REVISION_1,
                &raw mut made,
                ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(made))
    }

    fn pipe(&self, name: &str, first: bool) -> io::Result<NamedPipeServer> {
        let mut attributes = SECURITY_ATTRIBUTES {
            nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).unwrap_or(0),
            lpSecurityDescriptor: self.0,
            bInheritHandle: 0,
        };
        // SAFETY: a structure of the type it takes, with a descriptor that
        // lives as long as this does; both outlive the call.
        unsafe {
            ServerOptions::new()
                .first_pipe_instance(first)
                .create_with_security_attributes_raw(name, (&raw mut attributes).cast())
        }
    }
}

impl Drop for Allowed {
    fn drop(&mut self) {
        // SAFETY: made by the call that wants it freed this way, once.
        unsafe { LocalFree(self.0) };
    }
}

pub struct Door {
    name: String,
    allowed: Allowed,
    waiting: NamedPipeServer,
}

impl Door {
    /// In this process's session. An error if somebody else has it.
    pub fn open() -> io::Result<Self> {
        Self::open_at(&place()?)
    }

    pub fn open_at(name: &str) -> io::Result<Self> {
        let allowed = Allowed::new()?;
        let waiting = allowed.pipe(name, true)?;
        Ok(Self {
            name: name.to_owned(),
            allowed,
            waiting,
        })
    }

    pub async fn accept(&mut self) -> io::Result<Stream> {
        self.waiting.connect().await?;
        let next = self.allowed.pipe(&self.name, false)?;
        Ok(Stream::Server(std::mem::replace(&mut self.waiting, next)))
    }
}
