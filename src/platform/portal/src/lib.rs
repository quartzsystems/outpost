// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Asking a Linux desktop for what only it may allow: its portal shows people
//! what is asked, and answers once they have decided. There is no way around
//! it here. Whoever would send the device to sleep is asked as well ([`Awake`]).
//! All of this waits, so it is not for a runtime's own threads.

#![cfg(target_os = "linux")]

mod awake;
mod remote;

use std::{
    collections::HashMap,
    future::poll_fn,
    pin::Pin,
    sync::{
        atomic::{AtomicU32, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    thread,
    time::Duration,
};

use futures_core::Stream;
use serde::{Serialize, de::DeserializeOwned};
use zbus::{
    Connection, DynamicType, OwnedObjectPath, Proxy, Type, block_on, proxy::CacheProperties,
    wire::DynamicDeserialize,
};

pub use awake::Awake;
pub use remote::{Clipboard, Desktop, Refusal, Screen, Shown, can_ask, is_approved};
pub use zbus::{Fd, OwnedFd, OwnedVariant, Variant};

const DESKTOP: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const REQUEST: &str = "org.freedesktop.portal.Request";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Error(pub String);

impl From<zbus::Error> for Error {
    fn from(e: zbus::Error) -> Self {
        Self(match e {
            // What it says, without the name of the mistake.
            zbus::Error::MethodError(_, Some(said), _) => said,
            e => e.to_string(),
        })
    }
}

/// What is said beside a question.
pub type Options = HashMap<&'static str, Variant<'static>>;
/// What comes with an answer.
pub type Answer = HashMap<String, OwnedVariant>;

/// Some program's object on the bus, with one of its interfaces.
#[derive(Clone)]
pub struct Part(Proxy<'static>);

impl Part {
    fn on(bus: &Connection, who: &str, path: &str, interface: &str) -> Result<Self, Error> {
        let proxy = async {
            let builder = zbus::proxy::Builder::<Proxy<'static>>::new(bus)
                .destination(who.to_owned())
                .path(path.to_owned())
                .interface(interface.to_owned());
            builder.cache_properties(CacheProperties::No).build().await
        };
        Ok(Self(block_on(proxy)?))
    }

    /// One of any program that the desktop runs.
    pub fn of(who: &str, path: &str, interface: &str) -> Result<Self, Error> {
        Self::on(&block_on(Connection::session())?, who, path, interface)
    }

    pub fn call<B, R>(&self, method: &str, body: &B) -> Result<R, Error>
    where
        B: Serialize + DynamicType,
        R: for<'d> DynamicDeserialize<'d>,
    {
        Ok(block_on(self.0.call(method, body))?)
    }

    /// What it says under this name from now on, until this program ends.
    pub fn listen<T>(&self, signal: &str) -> Result<Receiver<T>, Error>
    where
        T: for<'d> DynamicDeserialize<'d> + Send + 'static,
    {
        let mut said = block_on(self.0.receive_signal(signal.to_owned()))?;
        let (say, hears) = mpsc::channel();
        thread::spawn(move || {
            while let Some(message) = block_on(poll_fn(|cx| Pin::new(&mut said).poll_next(cx))) {
                let Ok(body) = message.body().deserialize::<T>() else {
                    continue;
                };
                if say.send(body).is_err() {
                    break;
                }
            }
        });
        Ok(hears)
    }

    pub fn property<T: DeserializeOwned + Type>(&self, name: &str) -> Result<T, Error> {
        Ok(block_on(self.0.get_property(name))?)
    }
}

/// The desktop's portal, for whoever this program runs as.
#[derive(Clone)]
pub struct Portal {
    bus: Connection,
    /// How this program is called on the bus, as a part of a path.
    sender: String,
}

/// A name that no other question or session of this program has.
pub fn token() -> String {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    format!("outpost_{}_{count}", std::process::id())
}

impl Portal {
    /// Fails where nobody is signed in to a desktop that has one.
    pub fn open() -> Result<Self, Error> {
        let bus = block_on(Connection::session())?;
        let sender = bus
            .unique_name()
            .map(|name| name.trim_start_matches(':').replace('.', "_"))
            .ok_or_else(|| Error("the desktop gives no name".into()))?;
        Ok(Self { bus, sender })
    }

    fn at(&self, path: &str, interface: &str) -> Result<Part, Error> {
        Part::on(&self.bus, DESKTOP, path, interface)
    }

    /// One of its parts, which may be missing: this fails then.
    pub fn part(&self, interface: &str) -> Result<Part, Error> {
        self.at(PATH, interface)
    }

    /// Which version of a part there is; `None`: the desktop has none.
    pub fn version(&self, interface: &str) -> Option<u32> {
        self.part(interface).ok()?.property("version").ok()
    }

    /// Asks. `body` makes what the method takes, with the options in their
    /// place among it.
    pub fn ask<B: Serialize + DynamicType>(
        &self,
        interface: &str,
        method: &str,
        mut options: Options,
        body: impl FnOnce(Options) -> B,
    ) -> Result<Asked, Error> {
        let token = token();
        let path = format!("{PATH}/request/{}/{token}", self.sender);
        options.insert("handle_token", token.into());
        // It listens before it asks: some answer at once.
        let request = self.at(&path, REQUEST)?;
        let mut answers = block_on(request.0.receive_signal("Response"))?;
        let (say, said) = mpsc::channel();
        thread::spawn(move || {
            let next = poll_fn(|cx| Pin::new(&mut answers).poll_next(cx));
            let answer = block_on(next).map(|message| {
                let read = message.body().deserialize::<(u32, Answer)>();
                read.map_err(|e| Error(e.to_string()))
            });
            let _ = say.send(answer.unwrap_or_else(|| Err(Error("the desktop is gone".into()))));
        });
        let _: OwnedObjectPath = self.part(interface)?.call(method, &body(options))?;
        Ok(Asked { said, request })
    }

    /// Ends a session of one of its parts.
    pub fn close(&self, session: &str) {
        if let Ok(session) = self.at(session, "org.freedesktop.portal.Session") {
            let _: Result<(), _> = session.call("Close", &());
        }
    }
}

/// A question that people may be looking at.
pub struct Asked {
    said: Receiver<Result<(u32, Answer), Error>>,
    request: Part,
}

/// How it was answered.
#[derive(Debug)]
pub enum Said {
    Yes(Answer),
    /// Somebody said no, or closed it.
    No,
    NotYet,
}

impl Asked {
    pub fn wait(&self, time: Duration) -> Result<Said, Error> {
        match self.said.recv_timeout(time) {
            Ok(Ok((0, answer))) => Ok(Said::Yes(answer)),
            Ok(Ok(_)) => Ok(Said::No),
            Ok(Err(e)) => Err(e),
            Err(RecvTimeoutError::Timeout) => Ok(Said::NotYet),
            Err(RecvTimeoutError::Disconnected) => Err(Error("the desktop is gone".into())),
        }
    }

    /// Takes the question back, if it is still open.
    pub fn take_back(self) {
        let _: Result<(), _> = self.request.call("Close", &());
    }
}
