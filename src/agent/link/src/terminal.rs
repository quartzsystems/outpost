// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A terminal's own connection: what it shows never delays anything else the
//! agent has to say.

use std::path::Path;

use futures_util::{
    SinkExt, StreamExt,
    stream::{SplitSink, SplitStream},
};
use signing::Role;
use tokio::time::timeout;
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};
use wire::{AgentMessage, HANDSHAKE_LIMIT, server_message::Body};

use crate::{
    Error, Identity,
    net::{Address, Stream, connect as reach},
    session::{frame, goodbye, handshake, receive},
};

type Socket = WebSocketStream<Stream>;

pub struct Sender(SplitSink<Socket, Message>);
pub struct Receiver(SplitStream<Socket>);

/// Connects, and proves which device this is.
pub async fn connect(identity: &Path, version: &str) -> Result<(Sender, Receiver), Error> {
    let identity = Identity::load(identity)?;
    let address = Address::parse(&identity.server_url)?;
    let stream = reach(&address).await?;
    let shaking = handshake(&identity, &address, stream, Role::Terminal, version);
    let (socket, _) = timeout(HANDSHAKE_LIMIT, shaking)
        .await
        .map_err(|_| address.timed_out())??;
    let (to, from) = socket.split();
    Ok((Sender(to), Receiver(from)))
}

impl Sender {
    /// Waits for as long as the server does not take it, and is alive.
    pub async fn send(&mut self, message: impl Into<AgentMessage>) -> Result<(), Error> {
        let sent = self.0.send(frame(message.into())).await;
        sent.map_err(|_| Error::Closed(0))
    }

    pub async fn close(mut self) {
        goodbye(&mut self.0).await;
    }
}

impl Receiver {
    pub async fn next(&mut self) -> Result<Body, Error> {
        receive(&mut self.0).await
    }
}
