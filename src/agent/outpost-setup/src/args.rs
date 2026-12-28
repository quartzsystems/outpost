// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What the installer is asked to do, and where the device belongs.

use std::ffi::OsStr;

/// 32 bytes in base64url.
const TOKEN_LENGTH: usize = 43;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Install,
    Uninstall,
    Version,
    Help,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    pub command: Command,
    pub silent: bool,
    pub url: Option<String>,
    pub token: Option<String>,
}

impl Options {
    pub fn parse(arguments: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let mut options = Self {
            command: Command::Install,
            silent: false,
            url: None,
            token: None,
        };
        let mut arguments = arguments.into_iter().enumerate();
        while let Some((i, argument)) = arguments.next() {
            let (name, mut value) = match argument.split_once('=') {
                Some((name, value)) => (name.to_owned(), Some(value.to_owned())),
                None => (argument, None),
            };
            let mut take = || {
                value
                    .take()
                    .or_else(|| arguments.next().map(|(_, a)| a))
                    .ok_or(format!("{name} needs a value"))
            };
            match name.as_str() {
                "install" if i == 0 => {}
                "uninstall" if i == 0 => options.command = Command::Uninstall,
                "--version" | "-V" => options.command = Command::Version,
                "--help" | "-h" => options.command = Command::Help,
                "--silent" => options.silent = true,
                "--url" => options.url = Some(take()?),
                "--token" => options.token = Some(take()?),
                // Not repeated: it may be a token in the wrong place.
                _ => return Err("there is no such command or option".into()),
            }
            if value.is_some() {
                return Err(format!("{name} takes no value"));
            }
        }
        Ok(options)
    }
}

/// The server's address and the token in the file name the server gave the
/// installer: `outpost-setup--<host>--<token>`, with `_` before a port.
pub fn from_file_name(name: &OsStr) -> Option<(String, String)> {
    let name = without_copy_number(name.to_str()?);
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    let rest = name.strip_prefix("outpost-setup--")?;
    // The token may hold hyphens of its own, so it is counted from the end.
    let (host, token) = rest.split_at_checked(rest.len().checked_sub(TOKEN_LENGTH)?)?;
    let host = host.strip_suffix("--")?.replace('_', ":");
    let plain = |s: &str, more: &str| {
        s.chars()
            .all(|c| c.is_ascii_alphanumeric() || more.contains(c))
    };
    (!host.is_empty() && plain(&host, ".-:[]") && plain(token, "-_"))
        .then(|| (format!("https://{host}"), token.to_owned()))
}

/// Browsers put ` (1)` into the name of a second download: before the
/// extension, or what they take for one.
fn without_copy_number(name: &str) -> String {
    let Some((before, rest)) = name.split_once('(') else {
        return name.to_owned();
    };
    match rest.split_once(')') {
        Some((number, after))
            if !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()) =>
        {
            format!("{}{after}", before.trim_end())
        }
        _ => name.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn parse(line: &str) -> Result<Options, String> {
        Options::parse(line.split_whitespace().map(str::to_owned))
    }

    #[test]
    fn commands_and_options_are_read() {
        assert_eq!(parse("").unwrap().command, Command::Install);
        let o = parse("install --silent --url https://a.example --token=-x-").unwrap();
        assert!(o.silent);
        assert_eq!(o.url.as_deref(), Some("https://a.example"));
        assert_eq!(o.token.as_deref(), Some("-x-"));
        assert_eq!(
            parse("--token --odd").unwrap().token.as_deref(),
            Some("--odd")
        );
        assert_eq!(
            parse("uninstall --silent").unwrap().command,
            Command::Uninstall
        );
        assert_eq!(parse("--version").unwrap().command, Command::Version);
        for bad in ["remove", "--url", "--silent=yes", "--silent uninstall"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        assert!(!parse("s3cret").unwrap_err().contains("s3cret"));
    }

    #[test]
    fn the_file_name_says_where_the_device_belongs() {
        let token = "-Ab_".repeat(10) + "--x";
        assert_eq!(token.len(), TOKEN_LENGTH);
        let read = |name: String| from_file_name(OsStr::new(&name));
        let want = Some(("https://outpost.example.com".to_owned(), token.clone()));
        for name in [
            format!("outpost-setup--outpost.example.com--{token}"),
            format!("outpost-setup--outpost.example.com--{token}.exe"),
            format!("outpost-setup--outpost.example.com--{token} (1).exe"),
            format!("outpost-setup--outpost.example.com--{token}(12).exe"),
            format!("outpost-setup--outpost.example (2).com--{token}"),
        ] {
            assert_eq!(read(name.clone()), want, "{name}");
        }
        assert_eq!(
            read(format!("outpost-setup--a.example_8443--{token}.exe"))
                .unwrap()
                .0,
            "https://a.example:8443"
        );
        for name in [
            "outpost-setup".to_owned(),
            "outpost-setup.exe".to_owned(),
            format!("outpost-setup--{token}"),
            format!("outpost-setup----{token}"),
            format!("outpost-setup--a/b--{token}"),
            format!("outpost-setup--a.example--{}", &token[1..]),
            format!("other--a.example--{token}"),
        ] {
            assert_eq!(read(name.clone()), None, "{name}");
        }
    }
}
