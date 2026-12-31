// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A shell in a terminal that is not on any screen: the pseudo console on
//! Windows, a pseudo terminal on macOS and Linux.
//!
//! It runs as the account this program runs as and, under systemd, outside of
//! its sandbox: see `service::contained`. Whatever it started ends with it.

#[cfg(unix)]
#[path = "unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "windows.rs"]
mod platform;

use std::{
    io::{self, Read, Write},
    thread,
};

use tokio::sync::mpsc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    /// Windows PowerShell.
    PowerShell,
    CommandPrompt,
    /// The account's own, on macOS and Linux.
    Login,
}

impl Shell {
    pub fn is_here(self) -> bool {
        (self == Self::Login) == cfg!(unix)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub columns: u16,
    pub rows: u16,
}

impl Size {
    /// The nearest one that a terminal can have.
    pub fn new(columns: u32, rows: u32) -> Self {
        let side = |n: u32, least: u16| u16::try_from(n).unwrap_or(1000).clamp(least, 1000);
        Self {
            columns: side(columns, 2),
            rows: side(rows, 1),
        }
    }
}

/// Pieces that wait to be read, or to be typed. When there are more, whoever
/// made them waits.
const WAITING: usize = 4;
const PIECE: usize = 16 << 10;

/// A shell and its terminal. Dropping it ends both, with everything that the
/// shell started.
pub struct Terminal {
    /// What the shell shows. While nobody reads it, the shell waits.
    pub output: mpsc::Receiver<Vec<u8>>,
    /// What is typed. While the shell does not read it, sending waits.
    pub input: mpsc::Sender<Vec<u8>>,
    platform: platform::Terminal,
}

impl Terminal {
    /// Opens one. `name` is of letters, digits and dashes, and no other's.
    pub fn open(shell: Shell, size: Size, name: &str) -> io::Result<Self> {
        if !shell.is_here() {
            return Err(io::Error::other("this system does not have that shell"));
        }
        let (platform, reader, writer) = platform::Terminal::open(shell, size, name)?;
        let (shown, output) = mpsc::channel(WAITING);
        let (input, typed) = mpsc::channel(WAITING);
        // Threads, since neither can be called off. They end with the
        // terminal.
        let thread = |name: &str| {
            thread::Builder::new()
                .name(name.into())
                .stack_size(64 << 10)
        };
        thread("terminal output").spawn(move || read(reader, &shown))?;
        thread("terminal input").spawn(move || write(writer, typed))?;
        Ok(Self {
            output,
            input,
            platform,
        })
    }

    pub fn resize(&self, size: Size) -> io::Result<()> {
        self.platform.resize(size)
    }

    /// Waits until the shell has ended, and ends what it left running. The
    /// output then ends, too, after what is still to be read.
    pub async fn ended(&mut self) {
        self.platform.wait().await;
        self.platform.end().await;
    }

    /// Ends the shell and everything it started.
    pub async fn end(mut self) {
        // Whatever it still has to say is not wanted, and must not hold it up.
        self.output.close();
        while self.output.try_recv().is_ok() {}
        self.platform.end().await;
    }
}

fn read(mut from: impl Read, to: &mpsc::Sender<Vec<u8>>) {
    let mut piece = vec![0; PIECE];
    loop {
        match from.read(&mut piece) {
            Ok(0) => return,
            // Read on when nobody listens: a console closes only when it has
            // said everything.
            Ok(n) => {
                let _ = to.blocking_send(piece[..n].to_vec());
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            // A pseudo terminal ends with an error.
            Err(_) => return,
        }
    }
}

fn write(mut to: impl Write, mut from: mpsc::Receiver<Vec<u8>>) {
    while let Some(piece) = from.blocking_recv() {
        if to.write_all(&piece).is_err() {
            return;
        }
    }
}

/// Ends the terminals of a process that is no more, where the system did not.
pub fn end_leftovers() {
    #[cfg(target_os = "linux")]
    if service::contained::has_units() {
        service::contained::end_unit(&format!("{}*.service", platform::UNIT));
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::time::{Duration, Instant};

    use tokio::time::timeout;

    use super::*;

    /// PowerShell has taken more than 20 seconds to start on a busy computer.
    const SOON: Duration = Duration::from_secs(60);
    const SIZE: Size = Size {
        columns: 100,
        rows: 30,
    };

    struct Screen {
        terminal: Terminal,
        text: String,
    }

    impl Screen {
        fn open(name: &str) -> Self {
            let shell = if cfg!(windows) {
                Shell::CommandPrompt
            } else {
                Shell::Login
            };
            let name = format!("test-{}-{name}", std::process::id());
            Self {
                terminal: Terminal::open(shell, SIZE, &name).unwrap(),
                text: String::new(),
            }
        }

        async fn type_line(&self, line: &str) {
            let line = format!("{line}\r").into_bytes();
            self.terminal.input.send(line).await.unwrap();
        }

        /// Waits until this is shown, and forgets everything up to it.
        async fn until(&mut self, what: &str) {
            let began = Instant::now();
            loop {
                assert!(began.elapsed() < SOON, "no {what:?}, but much else");
                if let Some(at) = self.text.find(what) {
                    self.text.drain(..at + what.len());
                    return;
                }
                let piece = timeout(SOON, self.terminal.output.recv())
                    .await
                    .unwrap_or_else(|_| panic!("no {what:?} in {:?}", self.text))
                    .unwrap_or_else(|| panic!("ended without {what:?}: {:?}", self.text));
                self.text.push_str(&String::from_utf8_lossy(&piece));
            }
        }
    }

    /// Prints `made it`, which what is typed does not contain.
    const SAY: &str = if cfg!(windows) {
        "set X=it&call echo made %X%"
    } else {
        "echo made $((1))t | tr 1 i"
    };

    #[tokio::test]
    async fn it_shows_what_is_typed_and_ends_with_its_shell() {
        let mut s = Screen::open("say");
        s.type_line(SAY).await;
        s.until("made it").await;
        let mut output = std::mem::replace(&mut s.terminal.output, mpsc::channel(1).1);
        // On macOS a shell ends only once all it has shown is read.
        let shown = async {
            while let Some(piece) = output.recv().await {
                s.text.push_str(&String::from_utf8_lossy(&piece));
            }
        };
        // A shell that is just about to ask for the next line may lose what is
        // typed. One that has ended needs no second word.
        let ends = async {
            for _ in 0..4 {
                let _ = s.terminal.input.send(b"exit\r".to_vec()).await;
                if timeout(SOON / 4, s.terminal.ended()).await.is_ok() {
                    return true;
                }
            }
            false
        };
        let (has_ended, all_shown) = tokio::join!(ends, timeout(SOON * 2, shown));
        assert!(has_ended, "its shell goes on: {:?}", s.text);
        assert!(all_shown.is_ok(), "its output goes on: {:?}", s.text);
    }

    #[tokio::test]
    async fn it_has_a_size_that_changes() {
        let mut s = Screen::open("size");
        let ask = if cfg!(windows) {
            "powershell -NoProfile -Command \"$s=$Host.UI.RawUI.WindowSize; 'is ' + $s.Height + ' ' + $s.Width + '.'\""
        } else {
            "echo \"is $(stty size).\""
        };
        s.type_line(ask).await;
        s.until("is 30 100.").await;
        s.terminal.resize(Size::new(132, 43)).unwrap();
        // A shell that is just taking up its new size may lose what is typed.
        for _ in 0..5 {
            s.type_line(ask).await;
            if timeout(SOON / 4, s.until("is 43 132.")).await.is_ok() {
                s.terminal.end().await;
                return;
            }
        }
        panic!("it keeps its size: {:?}", s.text);
    }

    #[tokio::test]
    async fn control_c_gets_through_when_nobody_reads() {
        let mut s = Screen::open("interrupt");
        s.type_line(SAY).await;
        s.until("made it").await;
        s.type_line(if cfg!(windows) {
            "for /l %i in (1,1,100000000) do @echo 0123456789012345678901234567890123456789"
        } else {
            "yes 0123456789012345678901234567890123456789"
        })
        .await;
        s.until("890123456789\r\n0123").await;
        // It stands still, with little kept.
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(s.terminal.output.len() <= WAITING);
        s.terminal.input.send(vec![3]).await.unwrap();
        s.type_line(SAY).await;
        s.until("made it").await;
        s.terminal.end().await;
    }

    #[tokio::test]
    async fn everything_ends_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("ticks");
        let path = file.display();
        let mut s = Screen::open("nested");
        s.type_line(&if cfg!(windows) {
            format!("start /b cmd /d /c \"for /l %i in (1,1,600) do @(echo x>>{path}& ping -n 1 -w 100 192.0.2.1>nul)\"")
        } else {
            // In a process group of its own, and deaf to a hang-up.
            format!("nohup sh -c 'while :; do echo x >> {path}; sleep 0.1; done' >/dev/null 2>&1 &")
        })
        .await;
        let size = || std::fs::metadata(&file).map_or(0, |m| m.len());
        let began = Instant::now();
        while size() < 5 {
            assert!(began.elapsed() < SOON);
            // Read, as somebody would.
            let _ = timeout(Duration::from_millis(20), s.terminal.output.recv()).await;
        }
        timeout(SOON, s.terminal.end()).await.unwrap();
        let before = size();
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert_eq!(size(), before);
        // When it is only dropped, too.
        let mut s = Screen::open("dropped");
        s.type_line(SAY).await;
        s.until("made it").await;
        let Terminal {
            mut output,
            input: _input,
            platform,
        } = s.terminal;
        drop(platform);
        timeout(SOON, async { while output.recv().await.is_some() {} })
            .await
            .unwrap();
    }

    #[test]
    fn sizes_are_ones_a_terminal_can_have() {
        assert_eq!(
            Size::new(0, 0),
            Size {
                columns: 2,
                rows: 1
            }
        );
        assert_eq!(
            Size::new(u32::MAX, 24),
            Size {
                columns: 1000,
                rows: 24
            }
        );
        assert!(
            Terminal::open(
                if cfg!(windows) {
                    Shell::Login
                } else {
                    Shell::PowerShell
                },
                SIZE,
                "x"
            )
            .is_err()
        );
    }
}
