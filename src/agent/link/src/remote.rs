// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The connections of a remote desktop session, a device's and a viewer's:
//! frames both ways, whose meaning is not this crate's business.

use std::path::Path;

use futures_util::{
    SinkExt, StreamExt,
    stream::{SplitSink, SplitStream},
};
use signing::Role;
use tokio::time::timeout;
use tokio_tungstenite::{
    WebSocketStream, client_async_with_config,
    tungstenite::{
        Bytes, Error as WebSocketError, Message, client::IntoClientRequest,
        protocol::WebSocketConfig,
    },
};
use wire::{HANDSHAKE_LIMIT, RemoteTicket, SILENCE_LIMIT, remote::MAX_FRAME_BYTES};

use crate::{
    Error, Identity,
    net::{Address, Stream, connect as reach},
    session::{frame, goodbye, handshake},
};

type Socket = WebSocketStream<Stream>;

pub struct Sender(SplitSink<Socket, Message>);
pub struct Receiver(SplitStream<Socket>);

fn halves(socket: Socket) -> (Sender, Receiver) {
    let (to, from) = socket.split();
    (Sender(to), Receiver(from))
}

/// Connects a device for a session: proves which one it is, and presents the
/// ticket it was sent.
pub async fn connect_device(
    identity: &Path,
    version: &str,
    ticket: RemoteTicket,
) -> Result<(Sender, Receiver), Error> {
    let identity = Identity::load(identity)?;
    let address = Address::parse(&identity.server_url)?;
    let stream = reach(&address).await?;
    let shaking = handshake(&identity, &address, stream, Role::RemoteSession, version);
    let (mut socket, _) = timeout(HANDSHAKE_LIMIT, shaking)
        .await
        .map_err(|_| address.timed_out())??;
    let sent = socket.send(frame(ticket.into())).await;
    sent.map_err(|_| Error::Closed(0))?;
    Ok(halves(socket))
}

/// Connects a viewer, which has yet to say who it is.
pub async fn connect_viewer(server_url: &str) -> Result<(Sender, Receiver), Error> {
    let address = Address::parse(server_url)?;
    let stream = reach(&address).await?;
    let scheme = if address.secure { "wss" } else { "ws" };
    let request = format!("{scheme}://{}/api/v1/remote/viewer", address.authority)
        .into_client_request()
        .map_err(|e| address.protocol(e))?;
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_FRAME_BYTES))
        .max_frame_size(Some(MAX_FRAME_BYTES));
    let shaking = client_async_with_config(request, stream, Some(config));
    match timeout(HANDSHAKE_LIMIT, shaking).await {
        Ok(Ok((socket, _))) => Ok(halves(socket)),
        Ok(Err(WebSocketError::Http(answer))) => {
            Err(address.protocol(match answer.status().as_u16() {
                404 => "it is no Outpost server, or an older one".to_owned(),
                429 => "too many tries; wait a few minutes".to_owned(),
                status => format!("it answered {status}"),
            }))
        }
        Ok(Err(e)) => Err(address.protocol(e)),
        Err(_) => Err(address.timed_out()),
    }
}

impl Sender {
    /// Waits for as long as the other side does not take it, and is alive.
    pub async fn send(&mut self, frame: Bytes) -> Result<(), Error> {
        match timeout(SILENCE_LIMIT, self.0.send(Message::Binary(frame))).await {
            Ok(Ok(())) => Ok(()),
            _ => Err(Error::Closed(0)),
        }
    }

    pub async fn close(mut self) {
        goodbye(&mut self.0).await;
    }
}

impl Receiver {
    /// The next frame. An error once the connection is lost, or silent for
    /// too long.
    pub async fn next(&mut self) -> Result<Bytes, Error> {
        loop {
            match timeout(SILENCE_LIMIT, self.0.next()).await {
                Ok(Some(Ok(Message::Binary(frame)))) => return Ok(frame),
                Ok(Some(Ok(Message::Ping(_) | Message::Pong(_)))) => {}
                Ok(Some(Ok(Message::Close(f)))) => {
                    return Err(Error::Closed(f.map_or(0, |f| f.code.into())));
                }
                _ => return Err(Error::Closed(0)),
            }
        }
    }
}
