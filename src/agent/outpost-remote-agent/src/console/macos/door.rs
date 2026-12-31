// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The socket at which what runs in the desktops comes to the service.
//!
//! Whoever comes says with its first byte what it is: something that waits in a
//! desktop, which then says what can be done there and is told when a helper is
//! wanted; or a helper, with the ticket it was started with. Only this very
//! program is let in, and a helper only as the account whose desktop it is for.

use std::{
    collections::HashMap,
    fs,
    io::{self, Read, Write},
    net::Shutdown,
    os::unix::{
        fs::PermissionsExt as _,
        net::{UnixListener, UnixStream},
    },
    path::Path,
    sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc},
    thread,
    time::{Duration, Instant},
};

use service::desktops::{self, Peer};
use wire::RemoteDesktop;

use crate::{pipe, stage::Helper};

const WAITS: u8 = b'w';
const HELPS: u8 = b'h';

/// Somebody who comes says what it is within this.
const PATIENCE: Duration = Duration::from_secs(5);
/// A helper is there within this, on a Mac that has much else to do.
const START_LIMIT: Duration = Duration::from_secs(15);
/// A helper undoes what it did before it is ended.
const END_LIMIT: Duration = Duration::from_secs(2);

/// Something that waits in a desktop.
struct Waits {
    id: u32,
    uid: u32,
    to: UnixStream,
    said: Option<RemoteDesktop>,
}

/// A helper that is about to come: as whom, and who waits for it.
struct Expected {
    uid: u32,
    tell: mpsc::Sender<(UnixStream, Peer)>,
}

#[derive(Default)]
struct Inside {
    last: u32,
    waits: Vec<Waits>,
    expected: HashMap<u64, Expected>,
}

#[derive(Default)]
pub struct Door(Mutex<Inside>);

fn is_us(peer: &Peer) -> bool {
    std::env::current_exe().is_ok_and(|me| {
        let real = |p: &Path| p.canonicalize().ok();
        me == peer.program || real(&me).is_some() && real(&me) == real(&peer.program)
    })
}

/// Its end. The helper is asked to go, and ended if it does not.
struct Running {
    stream: UnixStream,
    process: i32,
}

impl Drop for Running {
    fn drop(&mut self) {
        // It ends when it reads nothing more, and then so does this.
        let _ = self.stream.shutdown(Shutdown::Write);
        let Ok(mut stream) = self.stream.try_clone() else {
            return desktops::kill(self.process);
        };
        let process = self.process;
        thread::spawn(move || {
            let _ = stream.set_read_timeout(Some(END_LIMIT));
            let mut rest = [0; 16 * 1024];
            // Whatever it still says, it does not say it for longer than this.
            let until = Instant::now() + END_LIMIT;
            while Instant::now() < until {
                match stream.read(&mut rest) {
                    Ok(0) => return,
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
            desktops::kill(process);
        });
    }
}

impl Door {
    fn inside(&self) -> MutexGuard<'_, Inside> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Lets in whoever comes, from now on.
    pub fn open(self: &Arc<Self>, path: &Path) -> io::Result<()> {
        match fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let listener = UnixListener::bind(path)?;
        // Every account's desktop comes; who may is looked at then.
        fs::set_permissions(path, fs::Permissions::from_mode(0o666))?;
        let this = self.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else {
                    // It has no room for more, and may have again.
                    thread::sleep(Duration::from_secs(1));
                    continue;
                };
                let this = this.clone();
                thread::spawn(move || {
                    if let Err(error) = this.greet(stream) {
                        tracing::debug!(%error, "somebody at the socket is gone");
                    }
                });
            }
        });
        Ok(())
    }

    fn greet(&self, mut stream: UnixStream) -> io::Result<()> {
        let peer = desktops::peer(&stream)?;
        if !is_us(&peer) {
            tracing::warn!(program = %peer.program.display(), "another program was sent away");
            return Ok(());
        }
        stream.set_read_timeout(Some(PATIENCE))?;
        let mut what = [0];
        stream.read_exact(&mut what)?;
        match what[0] {
            WAITS => {
                stream.set_read_timeout(None)?;
                self.waits(stream, &peer)
            }
            HELPS => {
                let mut ticket = [0; 8];
                stream.read_exact(&mut ticket)?;
                stream.set_read_timeout(None)?;
                let ticket = u64::from_be_bytes(ticket);
                let mut inside = self.inside();
                let is_theirs = |e: &Expected| e.uid == peer.uid;
                if inside.expected.get(&ticket).is_some_and(is_theirs)
                    && let Some(expected) = inside.expected.remove(&ticket)
                {
                    let _ = expected.tell.send((stream, peer));
                }
                Ok(())
            }
            _ => Err(io::ErrorKind::InvalidData.into()),
        }
    }

    /// Hears what it says for as long as it is there.
    fn waits(&self, mut stream: UnixStream, peer: &Peer) -> io::Result<()> {
        let to = stream.try_clone()?;
        let id = {
            let mut inside = self.inside();
            inside.last += 1;
            let id = inside.last;
            inside.waits.push(Waits {
                id,
                uid: peer.uid,
                to,
                said: None,
            });
            id
        };
        tracing::info!(id, uid = peer.uid, "a desktop is there");
        let ended = loop {
            match pipe::read::<RemoteDesktop>(&mut stream) {
                Ok(said) => {
                    let mut inside = self.inside();
                    let mut waits = inside.waits.iter_mut();
                    if let Some(waits) = waits.find(|w| w.id == id) {
                        waits.said = Some(said);
                    }
                }
                Err(e) => break e,
            }
        };
        self.inside().waits.retain(|w| w.id != id);
        tracing::info!(id, uid = peer.uid, "a desktop is gone");
        Err(ended)
    }

    /// All there are, each with its account, the newest last.
    pub fn desktops(&self) -> Vec<(u32, u32)> {
        self.inside().waits.iter().map(|w| (w.id, w.uid)).collect()
    }

    /// What can be done in one.
    pub fn said(&self, id: u32) -> Option<RemoteDesktop> {
        let inside = self.inside();
        inside.waits.iter().find(|w| w.id == id)?.said.clone()
    }

    /// Has a helper started in one.
    pub fn start(&self, id: u32, sent: u64, dropped: u64) -> io::Result<Helper> {
        let mut ticket = [0; 8];
        getrandom::fill(&mut ticket).map_err(io::Error::other)?;
        let number = u64::from_be_bytes(ticket);
        let (tell, told) = mpsc::channel();
        {
            let mut inside = self.inside();
            let waits = inside.waits.iter().find(|w| w.id == id);
            let waits = waits.ok_or(io::ErrorKind::NotFound)?;
            let uid = waits.uid;
            let mut to = waits.to.try_clone()?;
            // It may be there before this goes on.
            inside.expected.insert(number, Expected { uid, tell });
            to.write_all(&[sent.to_be_bytes(), dropped.to_be_bytes(), ticket].concat())?;
        }
        let came = told.recv_timeout(START_LIMIT);
        self.inside().expected.remove(&number);
        let (stream, peer) = came.map_err(|_| io::Error::other("no helper has come"))?;
        Ok(Helper {
            to: Box::new(stream.try_clone()?),
            from: Box::new(stream.try_clone()?),
            guard: Box::new(Running {
                stream,
                process: peer.process,
            }),
        })
    }
}

/// Goes to the service, which is root's.
fn knock(at: &Path) -> io::Result<UnixStream> {
    let stream = UnixStream::connect(at)?;
    let peer = desktops::peer(&stream)?;
    // Only for the tests it is not.
    if peer.uid != 0 && peer.process.cast_unsigned() != std::process::id() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(stream)
}

/// As something that waits in this desktop.
pub fn wait(at: &Path) -> io::Result<UnixStream> {
    let mut stream = knock(at)?;
    stream.write_all(&[WAITS])?;
    Ok(stream)
}

/// What a helper is started with, once the service wants one: SENT, DROPPED and
/// TICKET.
pub fn wanted(from: &mut impl Read) -> io::Result<[u64; 3]> {
    let mut numbers = [0; 3];
    for number in &mut numbers {
        let mut bytes = [0; 8];
        from.read_exact(&mut bytes)?;
        *number = u64::from_be_bytes(bytes);
    }
    Ok(numbers)
}

fn come_to(at: &Path, ticket: u64) -> io::Result<(UnixStream, UnixStream)> {
    let mut stream = knock(at)?;
    stream.write_all(&[&[HELPS][..], &ticket.to_be_bytes()].concat())?;
    Ok((stream.try_clone()?, stream))
}

/// As a helper: what to read from, and what to write to.
pub fn come(ticket: u64) -> io::Result<(UnixStream, UnixStream)> {
    come_to(Path::new(desktops::SOCKET), ticket)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use wire::remote_desktop::State;

    use super::*;

    fn until(what: &str, mut is_so: impl FnMut() -> bool) {
        let began = Instant::now();
        while !is_so() {
            assert!(began.elapsed() < Duration::from_secs(10), "{what}");
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_desktop_comes_and_starts_a_helper() {
        let folder = tempfile::tempdir().unwrap();
        let at = folder.path().join("door");
        let door = Arc::new(Door::default());
        door.open(&at).unwrap();
        assert!(door.start(1, 0, 0).is_err());

        let mut desktop = wait(&at).unwrap();
        let ready = RemoteDesktop {
            state: State::Ready.into(),
            ..RemoteDesktop::default()
        };
        pipe::write(&mut desktop, &ready).unwrap();
        until("what it says is known", || {
            let all = door.desktops();
            !all.is_empty() && door.said(all[0].0) == Some(ready.clone())
        });
        let id = door.desktops()[0].0;

        // It echoes what it is told, and ends as a helper does.
        let there = at.clone();
        let helper = thread::spawn(move || {
            let [sent, dropped, ticket] = wanted(&mut desktop).unwrap();
            // Nobody without the ticket is taken for it.
            let (mut stranger, _to) = come_to(&there, ticket ^ 1).unwrap();
            assert_eq!(stranger.read(&mut [0]).unwrap(), 0);
            let (mut from, mut to) = come_to(&there, ticket).unwrap();
            let mut heard = Vec::new();
            let mut byte = [0];
            while from.read(&mut byte).unwrap() == 1 {
                to.write_all(&byte).unwrap();
                heard.push(byte[0]);
            }
            (sent, dropped, heard)
        });
        let mut started = door.start(id, 7, 3).unwrap();
        started.to.write_all(b"hello").unwrap();
        let mut echo = [0; 5];
        started.from.read_exact(&mut echo).unwrap();
        assert_eq!(&echo, b"hello");
        drop(started);
        // Not killed: this would be the test itself.
        assert_eq!(helper.join().unwrap(), (7, 3, b"hello".to_vec()));
        // The desktop went with that thread.
        until("it is gone", || door.desktops().is_empty());
        assert!(door.start(id, 0, 0).is_err());
    }
}
