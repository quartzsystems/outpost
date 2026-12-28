// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Uses a terminal on a real device as a browser does, for the end-to-end
//! test of the agents.
//!
//! ```text
//! terminal SERVER ADDRESS windows|unix MARK
//! terminal SERVER ADDRESS refused REASON
//! ```
//!
//! ADDRESS is what the API answered to opening one, and the session's cookie
//! is in `OUTPOST_COOKIE`. It runs a command, changes the size, pastes 100 KB
//! and ends the terminal while a program it has started, with the number MARK
//! among its arguments, still runs. With `refused` the terminal must end at
//! once, for a reason that contains REASON.

use std::{process::ExitCode, time::Duration};

use sim::{Error, browser::Browser};

const SOON: Duration = Duration::from_secs(30);
const LINES: usize = 1000;

struct Terminal {
    browser: Browser,
    /// Everything shown so far, and up to where it was looked at.
    shown: String,
    seen: usize,
}

impl Terminal {
    /// Types this and waits until `expected` is shown after it.
    async fn say(&mut self, typed: &str, expected: &str) -> Result<(), Error> {
        let (shown, seen) = (&mut self.shown, self.seen);
        let found = self
            .browser
            .converse(typed.as_bytes(), SOON, |data| {
                shown.push_str(&String::from_utf8_lossy(data));
                shown[seen..].contains(expected)
            })
            .await;
        if let Err(e) = found {
            let last: String = self.shown[seen..].chars().rev().take(2000).collect();
            let last: String = last.chars().rev().collect();
            return Err(Error::Other(format!(
                "waiting for {expected:?}: {e}. Shown: {last:?}"
            )));
        }
        self.seen = self.shown.len();
        println!("ok: {expected}");
        Ok(())
    }
}

async fn run() -> Result<(), Error> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [server, address, system, mark] = &arguments[..] else {
        return Err(Error::Other(
            "usage: terminal SERVER ADDRESS windows|unix|refused MARK|REASON".into(),
        ));
    };
    let cookie = std::env::var("OUTPOST_COOKIE").map_err(|e| Error::Other(e.to_string()))?;
    let mut terminal = Terminal {
        browser: Browser::open(server, &cookie, address).await?,
        shown: String::new(),
        seen: 0,
    };
    if system == "refused" {
        while let Some(data) = terminal.browser.shown(SOON).await? {
            terminal.shown.push_str(&String::from_utf8_lossy(&data));
        }
        return match terminal.browser.ended {
            Some(reason) if reason.contains(mark.as_str()) => {
                println!("ok: refused, {reason:?}");
                Ok(())
            }
            ended => Err(Error::Other(format!(
                "ended: {ended:?}, shown: {:?}",
                terminal.shown
            ))),
        };
    }
    let windows = system == "windows";
    // What is typed is shown as well, so it must differ from the answer.
    if windows {
        terminal.say("\"sum-$(20 + 22)\"\r", "sum-42").await?;
    } else {
        terminal.say("echo sum-$((20 + 22))\r", "sum-42").await?;
    }
    terminal.browser.resize(132, 43).await?;
    if windows {
        terminal
            .say(
                "Start-Sleep 1; \"size-$([Console]::WindowWidth)-$([Console]::WindowHeight)\"\r",
                "size-132-43",
            )
            .await?;
    } else {
        terminal
            .say(
                "sleep 1; echo size-$(stty size | tr ' ' -)\r",
                "size-43-132",
            )
            .await?;
    }
    // Lines of 100 characters with their ends: 100,000.
    let line = "x".repeat(99) + "\r";
    let paste = line.repeat(LINES) + "end\r";
    if windows {
        let count = "$n = 0; while (($l = [Console]::ReadLine()) -ne 'end') \
                     { $n += $l.Length + 1 }; \"pasted-$n\"\r";
        terminal.say(count, "\n").await?;
    } else {
        let count = "stty -echo; n=0; while read -r l && [ \"$l\" != end ]; do \
                     n=$((n + ${#l} + 1)); done; stty echo; echo pasted-$n\r";
        terminal.say(count, "\n").await?;
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    terminal.say(&paste, "pasted-100000").await?;
    if windows {
        let ping =
            format!("Start-Process -NoNewWindow ping '-n {mark} 127.0.0.1'; \"left-$(1)\"\r");
        terminal.say(&ping, "left-1").await?;
    } else {
        let sleep = format!("sleep {mark} & echo left-$((1))\r");
        terminal.say(&sleep, "left-1").await?;
    }
    terminal.browser.disconnect().await?;
    while terminal.browser.ended.is_none() {
        terminal.browser.shown(SOON).await?;
    }
    println!("ok: ended, {:?}", terminal.browser.ended);
    Ok(())
}

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("terminal: {e}");
            ExitCode::FAILURE
        }
    }
}
