// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Printing a PDF on this computer: in the desktop's own dialog, or, where
//! there is none, on the printer that is set as the usual one.

use std::{
    collections::HashMap,
    io::Write,
    process::{Command, Stdio},
    time::Duration,
};

use portal::{Fd, OwnedVariant, Portal, Said};

use crate::Error;

const PRINT: &str = "org.freedesktop.portal.Print";
/// Nobody looks at a dialog for longer.
const PATIENCE: Duration = Duration::from_secs(60 * 60);

impl From<portal::Error> for Error {
    fn from(e: portal::Error) -> Self {
        Self(e.0)
    }
}

/// Prints it, unless somebody changes their mind: then false.
pub fn print(pdf: &[u8], name: &str, _window: isize) -> Result<bool, Error> {
    match Portal::open() {
        Ok(portal) if portal.version(PRINT).is_some() => ask(&portal, pdf, name),
        _ => usual(pdf, name),
    }
}

fn ask(portal: &Portal, pdf: &[u8], name: &str) -> Result<bool, Error> {
    type Settings = HashMap<String, OwnedVariant>;
    let none = Settings::new;
    let asked = portal.ask(PRINT, "PreparePrint", HashMap::new(), |options| {
        ("", name, none(), none(), options)
    })?;
    let answer = match asked.wait(PATIENCE)? {
        Said::Yes(answer) => answer,
        Said::No => return Ok(false),
        Said::NotYet => {
            asked.take_back();
            return Ok(false);
        }
    };
    let token = answer.get("token").and_then(|t| u32::try_from(t).ok());
    let token = token.ok_or_else(|| Error("the desktop does not say how to print".into()))?;
    let what = |e: std::io::Error| Error(format!("the pages cannot be passed on: {e}"));
    let mut file = tempfile::tempfile().map_err(what)?;
    file.write_all(pdf).map_err(what)?;
    std::io::Seek::rewind(&mut file).map_err(what)?;
    let options = HashMap::from([("token", token.into())]);
    let asked = portal.ask(PRINT, "Print", options, |options| {
        ("", name, Fd::from(&file), options)
    })?;
    match asked.wait(PATIENCE)? {
        Said::Yes(_) => Ok(true),
        Said::No | Said::NotYet => Err(Error("the desktop did not print it".into())),
    }
}

fn usual(pdf: &[u8], name: &str) -> Result<bool, Error> {
    let mut lp = Command::new("lp")
        .args(["-t", name, "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| Error("this computer has nothing to print with".into()))?;
    if let Some(mut to) = lp.stdin.take() {
        // If it does not take them, it says why.
        let _ = to.write_all(pdf);
    }
    let done = lp.wait_with_output().map_err(|e| Error(e.to_string()))?;
    if done.status.success() {
        return Ok(true);
    }
    let said = String::from_utf8_lossy(&done.stderr);
    Err(Error(said.trim().trim_start_matches("lp: ").to_owned()))
}
