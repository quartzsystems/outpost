// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! One agent's connection, from challenge to goodbye, and the next one.

use std::{path::PathBuf, pin::Pin, time::Duration};

use futures_util::{SinkExt, StreamExt};
use signing::{Handshake, Role};
use tokio::{
    sync::{mpsc, watch},
    time::{Instant, sleep, sleep_until, timeout},
};
use tokio_tungstenite::{
    WebSocketStream, client_async_with_config,
    tungstenite::{
        Error as WebSocketError, Message,
        client::IntoClientRequest,
        protocol::{CloseFrame, WebSocketConfig, frame::coding::CloseCode},
    },
};
use wire::{
    AgentMessage, HANDSHAKE_LIMIT, HEARTBEAT_EVERY, Heartbeat, Hello, MAX_MESSAGE_BYTES,
    SILENCE_LIMIT, ServerMessage, Welcome, close, server_message::Body,
};

use crate::{
    Error, Identity, Outbox, Queues,
    backoff::Backoff,
    net::{Address, Stream, connect},
    queue::Sending,
};

/// How long to leave a new address alone that did not work.
const MOVE_AGAIN: Duration = Duration::from_secs(10 * 60);

/// What an agent's connection reports to the agent.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The handshake succeeded, with what the server had to say.
    Connected(Welcome),
    /// Something for the agent itself: a policy, or a wish.
    Message(Body),
    Disconnected,
    /// The server knows this device no longer: it was archived. Told after
    /// every attempt.
    Revoked,
}

/// Everything a connection needs to know.
pub struct Link {
    pub role: Role,
    /// This agent's version.
    pub version: String,
    /// Read before every attempt.
    pub identity_file: PathBuf,
    pub outbox: Outbox,
    /// Emptied while connected, behind the outbox.
    pub queues: Option<Queues>,
    pub events: mpsc::UnboundedSender<Event>,
}

/// A connection on which both sides have agreed who they are.
struct Session {
    socket: WebSocketStream<Stream>,
    welcome: Welcome,
}

/// Why a session ended.
enum End {
    Lost(Error),
    /// The server is at a new address now, and this is the connection to it.
    Moved(Box<Session>),
}

impl Link {
    /// Connects, stays connected and connects again until `stop` is true.
    pub async fn run(self, mut stop: watch::Receiver<bool>) {
        tokio::select! {
            () = self.keep_connected() => {}
            _ = stop.wait_for(|s| *s) => {}
        }
    }

    async fn keep_connected(&self) {
        let mut backoff = Backoff::default();
        loop {
            let began = Instant::now();
            let (error, lasted) = match self.attempt().await {
                Ok(session) => {
                    let connected = Instant::now();
                    let error = self.stay(session).await;
                    self.outbox.disconnected();
                    let _ = self.events.send(Event::Disconnected);
                    (error, connected.elapsed())
                }
                Err(e) => (e, Duration::ZERO),
            };
            if error.is_revoked() {
                let _ = self.events.send(Event::Revoked);
            }
            let wait = backoff.next(lasted, error.is_revoked());
            tracing::warn!(
                %error,
                after_seconds = began.elapsed().as_secs(),
                next_in_seconds = wait.as_secs(),
                "not connected"
            );
            sleep(wait).await;
        }
    }

    async fn attempt(&self) -> Result<Session, Error> {
        let identity = Identity::load(&self.identity_file)?;
        self.open(&identity, &identity.server_url).await
    }

    /// Connects to `url` and completes the handshake.
    async fn open(&self, identity: &Identity, url: &str) -> Result<Session, Error> {
        let address = Address::parse(url)?;
        let stream = connect(&address).await?;
        let shaking = handshake(identity, &address, stream, self.role, &self.version);
        let (socket, welcome) = timeout(HANDSHAKE_LIMIT, shaking)
            .await
            .map_err(|_| address.timed_out())??;
        Ok(Session { socket, welcome })
    }

    /// Keeps a session going, across changes of the server's address.
    async fn stay(&self, mut session: Session) -> Error {
        loop {
            tracing::info!(role = %self.role, "connected");
            let _ = self.events.send(Event::Connected(session.welcome.clone()));
            match self.converse(session).await {
                End::Moved(next) => session = *next,
                End::Lost(error) => return error,
            }
        }
    }

    async fn converse(&self, mut session: Session) -> End {
        let socket = &mut session.socket;
        let mut heard = Instant::now();
        let mut said = Instant::now();
        let mut sending = Sending::new(self.queues.clone());
        // The server's address, tried beside this connection if it is new.
        let mut offered = session.welcome.server_url;
        let mut moving = Some(Box::pin(self.try_move(offered.clone(), Instant::now())));
        let lost = loop {
            tokio::select! {
                body = receive(socket) => {
                    heard = Instant::now();
                    match body {
                        Ok(Body::ServerUrlChanged(c)) => {
                            offered = c.server_url;
                            moving = Some(Box::pin(
                                self.try_move(offered.clone(), Instant::now()),
                            ));
                        }
                        Ok(Body::Acknowledge(a)) => sending.acknowledged(&a),
                        Ok(
                            body @ (Body::Policy(_)
                            | Body::Stream(_)
                            | Body::InventoryWanted(_)
                            | Body::CommandKey(_)
                            | Body::Job(_)
                            | Body::JobPart(_)
                            | Body::CancelRun(_)
                            | Body::WatchRuns(_)
                            | Body::OpenTerminal(_)
                            | Body::OpenRemoteSession(_)
                            | Body::UpdatePolicy(_)
                            | Body::UpdateReportWanted(_)
                            | Body::ForgetStored(_)
                            | Body::Uninstall(_)
                            | Body::CancelUninstall(_)
                            | Body::Communicator(_)),
                        ) => {
                            let _ = self.events.send(Event::Message(body));
                        }
                        // All are named, so that a new one cannot be forgotten here.
                        Ok(
                            Body::Heartbeat(_)
                            | Body::Challenge(_)
                            | Body::Welcome(_)
                            | Body::TerminalData(_)
                            | Body::TerminalSize(_)
                            | Body::TerminalEnd(_),
                        ) => {}
                        Err(e) => break e,
                    }
                }
                (serial, message) = self.outbox.first() => {
                    if let Err(e) = send(socket, message).await {
                        break e;
                    }
                    self.outbox.sent(serial);
                    said = Instant::now();
                }
                records = sending.next() => {
                    if let Err(e) = send(socket, records.into()).await {
                        break e;
                    }
                    said = Instant::now();
                }
                () = sleep_until(said + HEARTBEAT_EVERY) => {
                    if let Err(e) = send(socket, Heartbeat {}.into()).await {
                        break e;
                    }
                    said = Instant::now();
                }
                () = sleep_until(heard + SILENCE_LIMIT) => break Error::Closed(0),
                moved = next_address(&mut moving) => match moved {
                    Ok(Some(next)) => {
                        goodbye(socket).await;
                        return End::Moved(Box::new(next));
                    }
                    Ok(None) => moving = None,
                    Err(error) => {
                        tracing::warn!(%error, "the server's new address does not work yet");
                        moving = Some(Box::pin(
                            self.try_move(offered.clone(), Instant::now() + MOVE_AGAIN),
                        ));
                    }
                },
            }
        };
        // The server closes this connection as soon as it accepts the one to
        // its new address: that is no loss.
        if matches!(lost, Error::Closed(close::SUPERSEDED))
            && let Ok(Ok(Some(next))) = timeout(HANDSHAKE_LIMIT, next_address(&mut moving)).await
        {
            return End::Moved(Box::new(next));
        }
        End::Lost(lost)
    }

    /// Connects to the server's new address, and stores it only once that has
    /// worked. `None` if it is no new one.
    async fn try_move(&self, url: String, at: Instant) -> Result<Option<Session>, Error> {
        sleep_until(at).await;
        let identity = Identity::load(&self.identity_file)?;
        if url.is_empty() || url == identity.server_url {
            return Ok(None);
        }
        let session = self.open(&identity, &url).await?;
        tracing::info!(url, "the server has a new address");
        Identity::change(&self.identity_file, |i| i.server_url = url)?;
        Ok(Some(session))
    }
}

/// Opens the connection for a role, and proves which device this is.
pub(crate) async fn handshake(
    identity: &Identity,
    address: &Address,
    stream: Stream,
    role: Role,
    version: &str,
) -> Result<(WebSocketStream<Stream>, Welcome), Error> {
    let scheme = if address.secure { "wss" } else { "ws" };
    let request = format!("{scheme}://{}{}", address.authority, role.path())
        .into_client_request()
        .map_err(|e| address.protocol(e))?;
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE_BYTES))
        .max_frame_size(Some(MAX_MESSAGE_BYTES));
    let (mut socket, _) = client_async_with_config(request, stream, Some(config))
        .await
        .map_err(|e| address.protocol(e))?;

    let Body::Challenge(challenge) = receive(&mut socket).await? else {
        return Err(address.protocol("it did not begin with a challenge"));
    };
    let signature = Handshake {
        challenge: &challenge.nonce,
        device_id: &identity.device_id,
        role,
        host: &address.authority,
    }
    .sign(&identity.key);
    send(
        &mut socket,
        Hello {
            device_id: identity.device_id.clone(),
            version: version.to_owned(),
            host: address.authority.clone(),
            signature: signature.to_vec(),
            clock_ms: clock_ms(),
        }
        .into(),
    )
    .await?;
    match receive(&mut socket).await? {
        Body::Welcome(welcome) => Ok((socket, welcome)),
        _ => Err(address.protocol("it did not answer with a welcome")),
    }
}

/// This device's clock, in milliseconds since 1970.
pub fn clock_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

/// The outcome of a move that is under way; never, without one.
async fn next_address<F>(moving: &mut Option<Pin<Box<F>>>) -> F::Output
where
    F: Future,
{
    match moving {
        Some(attempt) => attempt.await,
        None => std::future::pending().await,
    }
}

/// Whether the server accepts this identity: connects once and leaves again.
pub async fn probe(identity: &Identity, version: &str) -> Result<(), Error> {
    let link = Link {
        role: Role::Remote,
        version: version.to_owned(),
        identity_file: PathBuf::new(),
        outbox: Outbox::default(),
        queues: None,
        events: mpsc::unbounded_channel().0,
    };
    let mut session = link.open(identity, &identity.server_url).await?;
    goodbye(&mut session.socket).await;
    Ok(())
}

/// The next thing the server says that this version knows.
pub(crate) async fn receive(
    socket: &mut (impl StreamExt<Item = Result<Message, WebSocketError>> + Unpin),
) -> Result<Body, Error> {
    let lost = |reason: String| Error::Protocol {
        host: "the server".into(),
        reason,
    };
    loop {
        match socket.next().await {
            Some(Ok(Message::Binary(frame))) => {
                match ServerMessage::from_frame(&frame).map_err(|e| lost(e.to_string()))? {
                    Some(body) => return Ok(body),
                    // Something newer than this agent. It still shows life.
                    None => return Ok(Body::Heartbeat(Heartbeat {})),
                }
            }
            Some(Ok(Message::Close(frame))) => {
                return Err(Error::Closed(frame.map_or(0, |f| f.code.into())));
            }
            Some(Ok(_)) => {}
            Some(Err(e)) => return Err(lost(e.to_string())),
            None => return Err(Error::Closed(0)),
        }
    }
}

async fn send(socket: &mut WebSocketStream<Stream>, message: AgentMessage) -> Result<(), Error> {
    let sent = socket.send(frame(message));
    // A connection that is gone may leave the buffers full and never fail.
    match timeout(SILENCE_LIMIT, sent).await {
        Ok(Ok(())) => Ok(()),
        _ => Err(Error::Closed(0)),
    }
}

pub(crate) fn frame(message: AgentMessage) -> Message {
    Message::Binary(message.to_frame().into())
}

pub(crate) async fn goodbye(socket: &mut (impl SinkExt<Message> + Unpin)) {
    let frame = CloseFrame {
        code: CloseCode::Normal,
        reason: "bye".into(),
    };
    let _ = timeout(Duration::from_secs(2), async {
        let _ = socket.send(Message::Close(Some(frame))).await;
        let _ = socket.close().await;
    })
    .await;
}
