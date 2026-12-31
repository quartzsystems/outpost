// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! An X server that does not turn its screens off.

use x11rb::{
    connection::RequestConnection,
    errors::ReplyError,
    protocol::screensaver::{self, ConnectionExt as _},
};

use super::server::{Server, failed};
use crate::Error;

/// Neither its screen saver nor saving energy begins for as long as this is
/// there: the server holds it to the connection.
pub struct Lit {
    _server: Server,
}

impl Lit {
    pub fn new() -> Result<Self, Error> {
        let server = super::server()?;
        suspend(&server).map_err(failed)?;
        Ok(Self { _server: server })
    }
}

fn suspend(server: &Server) -> Result<(), ReplyError> {
    let connection = &server.connection;
    if connection
        .extension_information(screensaver::X11_EXTENSION_NAME)?
        .is_none()
    {
        // Then there is nothing to hold off.
        return Ok(());
    }
    connection.screensaver_query_version(1, 1)?.reply()?;
    connection.screensaver_suspend(1)?.check()
}
