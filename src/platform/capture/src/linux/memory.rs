// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

#![allow(unsafe_code)]

//! Memory shared with an X server.

use std::{ptr::NonNull, slice};

use rustix::mm::{MapFlags, ProtFlags, mmap, munmap};
use x11rb::{
    connection::{Connection, RequestConnection},
    errors::ReplyOrIdError,
    protocol::shm::{self, ConnectionExt as _, Seg},
};

use super::server::Server;

/// Memory that the server writes pictures into.
pub struct Memory {
    pub segment: Seg,
    at: NonNull<u8>,
    length: usize,
}

impl Memory {
    /// Fails with a server on another computer, and with very old ones.
    pub fn new(server: &Server, length: usize) -> Result<Self, ReplyOrIdError> {
        let connection = &server.connection;
        let none = || ReplyOrIdError::from(x11rb::errors::ConnectionError::UnsupportedExtension);
        if connection
            .extension_information(shm::X11_EXTENSION_NAME)?
            .is_none()
        {
            return Err(none());
        }
        let version = connection.shm_query_version()?.reply()?;
        if (version.major_version, version.minor_version) < (1, 2) {
            return Err(none());
        }
        let segment = connection.generate_id()?;
        let size = u32::try_from(length).map_err(|_| none())?;
        let made = connection
            .shm_create_segment(segment, size, false)?
            .reply()?;
        // SAFETY: a new mapping, wherever there is room, of a file the server
        // made as large as this for the two of us.
        let at = unsafe {
            mmap(
                std::ptr::null_mut(),
                length,
                ProtFlags::READ,
                MapFlags::SHARED,
                &made.shm_fd,
                0,
            )
        };
        let at = at.ok().and_then(|at| NonNull::new(at.cast()));
        Ok(Self {
            segment,
            at: at.ok_or_else(none)?,
            length,
        })
    }

    /// Once the server has answered that it is done writing.
    pub fn bytes(&self) -> &[u8] {
        // SAFETY: the mapping is as long as this and lives as long as `self`.
        // The server writes only between a request and its answer, and every
        // request is made and waited for by the owner of `self`.
        unsafe { slice::from_raw_parts(self.at.as_ptr(), self.length) }
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        // SAFETY: mapped in `new`, and given back once. The server lets go of
        // its half with the connection.
        let _ = unsafe { munmap(self.at.as_ptr().cast(), self.length) };
    }
}
