// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What is at a point of an X server's screen: the desktop itself, or a window.
//! Which folder a file manager's window shows, only it knows.

use x11rb::{
    NONE,
    connection::Connection,
    errors::ReplyError,
    protocol::xproto::{AtomEnum, ConnectionExt as _, Window},
    rust_connection::RustConnection,
};

use super::Below;

/// A frame, what is in it, and what is in that: windows are not nested deeper
/// before one says what it is.
const DEEPEST: u32 = 6;

pub fn below(x: i32, y: i32) -> Result<Below, String> {
    let (server, screen) = x11rb::connect(None).map_err(|e| e.to_string())?;
    let root = server.setup().roots[screen].root;
    let is_desktop = is_desktop(&server, root, x, y).map_err(|e| e.to_string())?;
    let folder = is_desktop.then(service::logins::desktop_folder).flatten();
    Ok(folder.map_or(Below::Nowhere, Below::Desktop))
}

fn is_desktop(server: &RustConnection, root: Window, x: i32, y: i32) -> Result<bool, ReplyError> {
    let atom = |name: &str| -> Result<u32, ReplyError> {
        let atom = server.intern_atom(false, name.as_bytes())?;
        Ok(atom.reply()?.atom)
    };
    let kind = atom("_NET_WM_WINDOW_TYPE")?;
    let desktop = atom("_NET_WM_WINDOW_TYPE_DESKTOP")?;
    let side = |v: i32| i16::try_from(v).unwrap_or(i16::MAX);
    let mut window = root;
    for _ in 0..DEEPEST {
        let at = server.translate_coordinates(root, window, side(x), side(y))?;
        let child = at.reply()?.child;
        if child == NONE {
            break;
        }
        let kinds = server.get_property(false, child, kind, AtomEnum::ATOM, 0, 16)?;
        let kinds = kinds.reply()?;
        let mut kinds = kinds.value32().into_iter().flatten().peekable();
        if kinds.peek().is_some() {
            return Ok(kinds.any(|k| k == desktop));
        }
        window = child;
    }
    // Nothing lies on it there.
    Ok(window == root)
}
