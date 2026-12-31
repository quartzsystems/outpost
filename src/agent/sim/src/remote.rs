// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Both sides of a remote desktop session, for the server's tests and the
//! load test: they agree on keys and seal what they say as real ones do, and
//! let their caller see, and break, each step.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use session::channel::{Agreed, Half, Opener, Sealer, Side};
use signing::{Command, PublicKey, Purpose, Role, SessionKey};
use tokio::net::TcpStream;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message};
use wire::{
    HANDSHAKE_LIMIT, Message as _, RemoteTicket,
    remote::{
        DeviceKey, Frame, Relay, Resume, SessionOrder, ViewerHello, ViewerWelcome, relay::Body,
        viewer_hello::Who,
    },
    server_message,
};

use crate::{Connection, Device, Error, now_ms, other};

/// Either side's connection.
pub struct Link {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    pub agreed: Option<Agreed>,
    pub keys: Option<(Sealer, Opener)>,
}

impl Link {
    fn new(socket: WebSocketStream<MaybeTlsStream<TcpStream>>) -> Self {
        Self {
            socket,
            agreed: None,
            keys: None,
        }
    }

    pub async fn say(&mut self, message: impl Into<Relay>) -> Result<(), Error> {
        self.send_raw(message.into().to_frame().to_vec()).await
    }

    pub async fn send_raw(&mut self, frame: Vec<u8>) -> Result<(), Error> {
        self.socket
            .send(Message::Binary(frame.into()))
            .await
            .map_err(other)
    }

    /// Seals a message and sends it.
    pub async fn seal(&mut self, message: &impl wire::Message) -> Result<(), Error> {
        let (sealer, _) = self.keys.as_mut().ok_or_else(|| other("not joined"))?;
        let frame = sealer.seal(message).map_err(other)?;
        self.socket
            .send(Message::Binary(frame))
            .await
            .map_err(other)
    }

    /// The next frame, whoever it is from. Pings are skipped.
    pub async fn next(&mut self) -> Result<Frame, Error> {
        loop {
            match self.socket.next().await {
                Some(Ok(Message::Binary(frame))) => match Frame::read(frame) {
                    Ok(Some(Frame::Relay(Body::Ping(_))) | None) => {}
                    Ok(Some(frame)) => return Ok(frame),
                    Err(_) => return Err(other("a malformed frame")),
                },
                Some(Ok(Message::Close(f))) => {
                    return Err(Error::Closed(f.map_or(0, |f| f.code.into())));
                }
                Some(Ok(_)) => {}
                Some(Err(e)) => return Err(other(e)),
                None => return Err(Error::Closed(0)),
            }
        }
    }

    pub async fn next_within(&mut self, limit: Duration) -> Result<Frame, Error> {
        tokio::time::timeout(limit, self.next())
            .await
            .map_err(|_| other("nothing came in time"))?
    }

    /// The next thing the server itself says.
    pub async fn told(&mut self) -> Result<Body, Error> {
        loop {
            if let Frame::Relay(body) = self.next_within(HANDSHAKE_LIMIT).await? {
                return Ok(body);
            }
        }
    }

    /// Waits until both are there, and takes the keys of that epoch.
    pub async fn joined(&mut self) -> Result<u32, Error> {
        loop {
            match self.told().await? {
                Body::Joined(j) => {
                    let agreed = self.agreed.as_mut().ok_or_else(|| other("no keys yet"))?;
                    self.keys = Some(agreed.enter(j.epoch).map_err(other)?);
                    return Ok(j.epoch);
                }
                Body::Ended(e) => return Err(other(e.reason)),
                _ => {}
            }
        }
    }

    /// The next thing the other side sealed, opened.
    pub async fn opened(&mut self) -> Result<Vec<u8>, Error> {
        loop {
            match self.next().await? {
                Frame::Sealed(epoch, sealed) => {
                    let (_, opener) = self.keys.as_mut().ok_or_else(|| other("not joined"))?;
                    if epoch == opener.epoch() {
                        return Ok(opener.open(sealed).map_err(other)?.to_vec());
                    }
                }
                Frame::Relay(Body::Ended(e)) => return Err(other(e.reason)),
                Frame::Relay(_) => {}
            }
        }
    }

    /// Why the session ended.
    pub async fn ended(&mut self, limit: Duration) -> Result<String, Error> {
        let until = tokio::time::Instant::now() + limit;
        loop {
            let left = until.saturating_duration_since(tokio::time::Instant::now());
            if let Frame::Relay(Body::Ended(e)) = self.next_within(left).await? {
                return Ok(e.reason);
            }
        }
    }
}

/// A viewer.
pub struct Viewer {
    pub link: Link,
    pub half: Half,
    pub welcome: ViewerWelcome,
}

/// The ticket in a link the web app opens.
pub fn ticket_in(link: &str) -> &str {
    link.split_once("ticket=").map_or("", |(_, t)| t)
}

/// Connects, says who it is, and returns the first answer.
pub async fn hello(server: &str, hello: ViewerHello) -> Result<(Link, Body), Error> {
    let url = server.replacen("http://", "ws://", 1) + "/api/v1/remote/viewer";
    let (socket, _) = tokio_tungstenite::connect_async(url).await.map_err(other)?;
    let mut link = Link::new(socket);
    link.say(hello).await?;
    let answer = link.told().await?;
    Ok((link, answer))
}

impl Viewer {
    pub async fn open(server: &str, ticket: &str) -> Result<Self, Error> {
        Self::come(server, Who::Ticket(ticket.to_owned()), Half::generate()).await
    }

    /// Comes back after its connection was lost.
    pub async fn resume(self, server: &str) -> Result<Self, Error> {
        let who = Who::Resume(Resume {
            session_id: self.welcome.session_id.clone(),
            secret: self.welcome.secret.clone(),
        });
        drop(self.link.socket);
        let agreed = self.link.agreed;
        let mut viewer = Self::come(server, who, Ok(self.half)).await?;
        viewer.link.agreed = agreed;
        Ok(viewer)
    }

    async fn come(
        server: &str,
        who: Who,
        half: Result<Half, session::channel::Error>,
    ) -> Result<Self, Error> {
        let half = half.map_err(other)?;
        let (link, answer) = hello(
            server,
            ViewerHello {
                who: Some(who),
                key: half.public().to_vec(),
                version: "0.1.0".to_owned(),
                not_now: true,
                system: String::new(),
            },
        )
        .await?;
        match answer {
            Body::ViewerWelcome(welcome) => Ok(Self {
                link,
                half,
                welcome,
            }),
            Body::Ended(e) => Err(other(e.reason)),
            _ => Err(other("the server did not answer with a welcome")),
        }
    }

    /// Waits for the device's key and checks it, then until both are joined.
    pub async fn joined(&mut self) -> Result<u32, Error> {
        if self.link.agreed.is_none() {
            loop {
                match self.link.told().await? {
                    Body::DeviceKey(key) => {
                        let by = PublicKey::from_bytes(&self.welcome.device_key).map_err(other)?;
                        SessionKey {
                            session_id: &self.welcome.session_id,
                            viewer: &self.half.public(),
                            device: &key.key,
                        }
                        .verify(&by, &key.signature)
                        .map_err(other)?;
                        let id = &self.welcome.session_id;
                        let agreed = self.half.agree(Side::Viewer, id, &key.key);
                        self.link.agreed = Some(agreed.map_err(other)?);
                        break;
                    }
                    Body::Ended(e) => return Err(other(e.reason)),
                    _ => {}
                }
            }
        }
        self.link.joined().await
    }
}

/// The device's side: the key it made, and the ticket it comes with.
pub struct DeviceSide {
    pub link: Link,
    pub ticket: RemoteTicket,
    pub key: DeviceKey,
}

impl Device {
    /// Checks a session's order as a real device does.
    pub fn verify_order(&self, ticket: &RemoteTicket) -> Result<SessionOrder, Error> {
        Command {
            purpose: Purpose::RemoteSession,
            device_id: &self.id,
            id: &ticket.session_id,
            expires_at: ticket.expires_at,
            content: &ticket.order,
        }
        .verify(
            &self.command_key,
            &ticket.signature,
            self.clock_ms.unwrap_or_else(now_ms) / 1000,
        )
        .map_err(other)?;
        SessionOrder::decode(&*ticket.order).map_err(other)
    }

    /// Opens a session's own connection and presents its ticket, no more.
    pub async fn present(&self, ticket: RemoteTicket) -> Result<Link, Error> {
        let role = Role::RemoteSession;
        let (mut connection, nonce) = Connection::open(&self.server, role).await?;
        connection.send(self.hello(role, &nonce)?).await?;
        match connection.next_within(HANDSHAKE_LIMIT).await? {
            server_message::Body::Welcome(_) => {}
            _ => return Err(other("the server did not answer with a welcome")),
        }
        connection.send(ticket).await?;
        Ok(Link::new(connection.socket))
    }

    /// Takes an order: checks it, makes a key, and joins.
    pub async fn join(&self, ticket: RemoteTicket) -> Result<DeviceSide, Error> {
        let order = self.verify_order(&ticket)?;
        let half = Half::generate().map_err(other)?;
        let agreed = half
            .agree(Side::Device, &ticket.session_id, &order.viewer_key)
            .map_err(other)?;
        let key = DeviceKey {
            key: half.public().to_vec(),
            signature: SessionKey {
                session_id: &ticket.session_id,
                viewer: &order.viewer_key,
                device: &half.public(),
            }
            .sign(&self.key)
            .to_vec(),
        };
        let mut link = self.present(ticket.clone()).await?;
        link.say(key.clone()).await?;
        link.agreed = Some(agreed);
        Ok(DeviceSide { link, ticket, key })
    }

    /// Comes back after its connection was lost.
    pub async fn rejoin(&self, side: DeviceSide) -> Result<DeviceSide, Error> {
        drop(side.link.socket);
        let mut link = self.present(side.ticket.clone()).await?;
        link.say(side.key.clone()).await?;
        link.agreed = side.link.agreed;
        Ok(DeviceSide { link, ..side })
    }
}

impl Connection {
    /// The next session order.
    pub async fn next_order(&mut self, limit: Duration) -> Result<RemoteTicket, Error> {
        loop {
            if let server_message::Body::OpenRemoteSession(o) = self.next_within(limit).await? {
                return o.ticket.ok_or_else(|| other("an order without a ticket"));
            }
        }
    }
}
