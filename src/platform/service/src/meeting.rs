// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Where two of Outpost's programs in one logon session meet: a named pipe on
//! Windows, a socket in the person's own directory elsewhere. Only the system
//! and whoever is signed in to that session get in. Nothing that comes through
//! is more than that person may do anyway: any program of theirs can say it.

#[cfg(unix)]
#[path = "meeting_unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "meeting_windows.rs"]
mod platform;

use std::io;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadHalf, WriteHalf, split};

pub use platform::Door;

/// What is said here is short.
const MOST: usize = 4096;

/// One end of a conversation.
pub struct Hearing(ReadHalf<platform::Stream>);
pub struct Saying(WriteHalf<platform::Stream>);

fn ends(stream: platform::Stream) -> (Hearing, Saying) {
    let (hear, say) = split(stream);
    (Hearing(hear), Saying(say))
}

/// Meets who waits at the [`Door`] of this session. An error if nobody does.
pub async fn meet() -> io::Result<(Hearing, Saying)> {
    platform::connect().await.map(ends)
}

impl Door {
    /// The next one who comes.
    pub async fn next(&mut self) -> io::Result<(Hearing, Saying)> {
        self.accept().await.map(ends)
    }
}

async fn hear(from: &mut (impl AsyncRead + Unpin)) -> io::Result<Vec<u8>> {
    let size = from.read_u32().await? as usize;
    if size > MOST {
        return Err(io::Error::other("a message that is too long"));
    }
    let mut bytes = vec![0; size];
    from.read_exact(&mut bytes).await?;
    Ok(bytes)
}

async fn say(to: &mut (impl AsyncWrite + Unpin), message: &[u8]) -> io::Result<()> {
    let size = u32::try_from(message.len()).map_err(io::Error::other)?;
    let mut bytes = size.to_be_bytes().to_vec();
    bytes.extend_from_slice(message);
    to.write_all(&bytes).await?;
    to.flush().await
}

impl Hearing {
    /// What the other says next; an error once it is gone. Must not be called
    /// off in between.
    pub async fn next(&mut self) -> io::Result<Vec<u8>> {
        hear(&mut self.0).await
    }
}

impl Saying {
    pub async fn say(&mut self, message: &[u8]) -> io::Result<()> {
        say(&mut self.0, message).await
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[tokio::test]
    async fn two_programs_meet_and_the_next_ones_too() {
        #[cfg(unix)]
        let dir = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        let at = dir.path().join("door");
        #[cfg(windows)]
        let at = format!(r"\\.\pipe\outpost-test-{}", std::process::id());
        assert!(platform::connect_at(&at).await.is_err());
        let mut door = Door::open_at(&at).unwrap();
        #[cfg(windows)]
        assert!(Door::open_at(&at).is_err());
        for n in 0..3u8 {
            let (ours, theirs) = tokio::join!(door.next(), platform::connect_at(&at));
            let (mut hear, mut speak) = ours.unwrap();
            let (mut hears, mut speaks) = ends(theirs.unwrap());
            // Both ways, also while the other end is being listened to.
            let listening = tokio::spawn(async move { (hears.next().await, hears) });
            speaks.say(&[n, 1]).await.unwrap();
            assert_eq!(hear.next().await.unwrap(), [n, 1]);
            speak.say(&[]).await.unwrap();
            let (heard, hears) = listening.await.unwrap();
            assert_eq!(heard.unwrap(), Vec::<u8>::new());
            drop((hears, speaks));
            assert!(hear.next().await.is_err());
        }
        drop(door);
        assert!(platform::connect_at(&at).await.is_err());
    }
}
