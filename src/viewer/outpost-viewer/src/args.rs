// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What the viewer is started with. Windows starts it with a link that any
//! page may have made, so that a link comes alone and is nothing but a link.

use std::path::PathBuf;

use client::link::Link;

pub const HELP: &str = "\
Outpost Viewer

  outpost-viewer                    get ready to open links from Outpost
  outpost-viewer LINK [OPTIONS]     take part in the session LINK is for

  --record FILE     write when every picture was captured, sent and shown to FILE
  --statistics      open with the statistics
  --software        have the device leave its hardware encoders alone
  --no-h264         have it use Outpost's own codec, as without H.264
  --pattern WxH     show a moving test pattern of this size instead of the screen
  --full-screen     open in full screen
  --pop-out         give every monitor but the first a window of its own
  --drop FILE       drop FILE onto the middle of the picture
  --headless        no window: check the pattern's pictures and say how it went
  --seconds N       stop after so long; 60 with --headless
  --pictures N      with --headless: stop after so many pictures";

/// How to take part.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    pub record: Option<PathBuf>,
    pub statistics: bool,
    pub software: bool,
    pub no_h264: bool,
    pub pattern: Option<(u32, u32)>,
    pub full_screen: bool,
    pub pop_out: bool,
    pub drop: Option<PathBuf>,
    pub headless: bool,
    pub pictures: Option<u64>,
    pub seconds: Option<u64>,
}

#[derive(Clone, PartialEq, Eq)]
pub enum What {
    Ready,
    Help,
    Session(Link, Options),
}

fn size(text: &str) -> Option<(u32, u32)> {
    let (w, h) = text.split_once('x')?;
    Some((w.parse().ok()?, h.parse().ok()?))
}

/// Reads the arguments; the error is for people.
pub fn parse(arguments: &[String]) -> Result<What, String> {
    let not_a_link = || "This is not a link to an Outpost session.".to_owned();
    match arguments {
        [] => return Ok(What::Ready),
        [help] if help == "--help" || help == "-h" => return Ok(What::Help),
        // From Windows: whatever else is there came with the link.
        [first, rest @ ..] if first == "--link" => {
            return match rest {
                // From the menu of a Linux desktop, which has no link then.
                [] => Ok(What::Ready),
                [link] => Link::parse(link)
                    .map(|link| What::Session(link, Options::default()))
                    .ok_or_else(not_a_link),
                _ => Err(not_a_link()),
            };
        }
        _ => {}
    }
    let mut options = Options::default();
    let mut link = None;
    let mut rest = arguments.iter();
    while let Some(argument) = rest.next() {
        let mut value = || {
            rest.next()
                .map(String::as_str)
                .ok_or_else(|| format!("{argument} needs a value."))
        };
        let wrong = |v: &str| format!("{argument} cannot be {v}.");
        match argument.as_str() {
            "--record" => options.record = Some(value()?.into()),
            "--drop" => options.drop = Some(value()?.into()),
            "--statistics" => options.statistics = true,
            "--software" => options.software = true,
            "--no-h264" => options.no_h264 = true,
            "--full-screen" => options.full_screen = true,
            "--pop-out" => options.pop_out = true,
            "--headless" => options.headless = true,
            "--pattern" => {
                let v = value()?;
                options.pattern = Some(size(v).ok_or_else(|| wrong(v))?);
            }
            "--pictures" => {
                let v = value()?;
                options.pictures = Some(v.parse().map_err(|_| wrong(v))?);
            }
            "--seconds" => {
                let v = value()?;
                options.seconds = Some(v.parse().map_err(|_| wrong(v))?);
            }
            v if link.is_none() && !v.starts_with('-') => {
                link = Some(Link::parse(v).ok_or_else(not_a_link)?);
            }
            v => return Err(format!("{v} is not known. See --help.")),
        }
    }
    let link = link.ok_or("There is no link. See --help.")?;
    Ok(What::Session(link, options))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    const LINK: &str = "outpost://session?server=o.example.com&ticket=t";

    fn read(arguments: &[&str]) -> Result<What, String> {
        let owned: Vec<String> = arguments.iter().map(|a| (*a).to_owned()).collect();
        parse(&owned)
    }

    #[test]
    fn without_a_link_it_gets_ready() {
        for arguments in [&[][..], &["--link"]] {
            assert!(matches!(read(arguments), Ok(What::Ready)));
        }
    }

    #[test]
    fn a_link_cannot_bring_options() {
        assert!(matches!(
            read(&["--link", LINK]),
            Ok(What::Session(_, options)) if options == Options::default()
        ));
        for bad in [
            &["--link", LINK, "--record", "C:\\a"][..],
            &["--link", "--record", LINK],
            &["--link", "https://example.com"],
        ] {
            assert!(read(bad).is_err());
        }
    }

    #[test]
    fn people_may_say_more() {
        let what = read(&[
            LINK,
            "--pattern",
            "1920x1080",
            "--record",
            "a.csv",
            "--headless",
            "--seconds",
            "5",
        ]);
        let Ok(What::Session(link, options)) = what else {
            panic!("not read");
        };
        assert_eq!(link.server, "o.example.com");
        assert_eq!(options.pattern, Some((1920, 1080)));
        assert_eq!(options.record, Some("a.csv".into()));
        assert_eq!((options.headless, options.seconds), (true, Some(5)));
        assert!(matches!(read(&[]), Ok(What::Ready)));
        for bad in [
            &[LINK, "--pattern", "big"][..],
            &["--record"],
            &["--what", LINK],
        ] {
            assert!(read(bad).is_err());
        }
    }
}
