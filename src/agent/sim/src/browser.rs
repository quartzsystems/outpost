// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The browser's side of a terminal.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{Message, client::IntoClientRequest},
};

use crate::{Error, other};

/// As the web UI does it: what was typed goes in messages of this size, and no
/// further ahead of the device than that.
const FRAME: usize = 16 << 10;
const AHEAD: u64 = 64 << 10;

pub struct Browser {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    /// Up to where it has everything.
    position: u64,
    sent: u64,
    taken: u64,
    /// Why the terminal ended, once it has.
    pub ended: Option<String>,
}

impl Browser {
    /// Connects to a terminal's address with a session's cookie.
    pub async fn open(server: &str, cookie: &str, address: &str) -> Result<Self, Error> {
        let url = server.replacen("http://", "ws://", 1) + address;
        let mut request = url.into_client_request().map_err(other)?;
        let cookie = cookie.parse().map_err(other)?;
        request.headers_mut().insert("cookie", cookie);
        let (socket, _) = connect_async(request).await.map_err(other)?;
        Ok(Self {
            socket,
            position: 0,
            sent: 0,
            taken: 0,
            ended: None,
        })
    }

    /// What is shown next. It counts as drawn at once. `None` after `limit`,
    /// or when the terminal has ended.
    pub async fn shown(&mut self, limit: Duration) -> Result<Option<Vec<u8>>, Error> {
        let until = tokio::time::Instant::now() + limit;
        while self.ended.is_none() {
            let Ok(message) = tokio::time::timeout_at(until, self.socket.next()).await else {
                break;
            };
            match message {
                Some(Ok(Message::Binary(data))) => {
                    self.position += data.len() as u64;
                    let drawn = json!({ "type": "drawn", "position": self.position });
                    self.say(&drawn).await?;
                    return Ok(Some(data.into()));
                }
                Some(Ok(Message::Text(text))) => self.heard(&text),
                Some(Ok(Message::Close(_))) | None => {
                    return Err(other("the terminal's connection was closed"));
                }
                Some(Ok(_)) => {}
                Some(Err(e)) => return Err(other(e)),
            }
        }
        Ok(None)
    }

    fn heard(&mut self, text: &str) {
        let said: Value = serde_json::from_str(text).unwrap_or(Value::Null);
        match said["type"].as_str() {
            Some("attached") => self.position = said["position"].as_u64().unwrap_or(0),
            Some("typed") => self.taken = said["bytes"].as_u64().unwrap_or(0),
            Some("ended") => {
                self.ended = Some(said["reason"].as_str().unwrap_or_default().to_owned());
            }
            _ => {}
        }
    }

    async fn say(&mut self, control: &Value) -> Result<(), Error> {
        let text = Message::Text(control.to_string().into());
        self.socket.send(text).await.map_err(other)
    }

    pub async fn resize(&mut self, columns: u32, rows: u32) -> Result<(), Error> {
        self.say(&json!({ "type": "size", "columns": columns, "rows": rows }))
            .await
    }

    /// Ends the shell.
    pub async fn disconnect(&mut self) -> Result<(), Error> {
        self.say(&json!({ "type": "end" })).await
    }

    /// Types this, and gives what is shown to `take` until it says that it
    /// has seen enough, which must be within `limit`.
    pub async fn converse(
        &mut self,
        typed: &[u8],
        limit: Duration,
        mut take: impl FnMut(&[u8]) -> bool,
    ) -> Result<(), Error> {
        let until = tokio::time::Instant::now() + limit;
        let mut left = typed.chunks(FRAME).peekable();
        loop {
            while self.sent - self.taken < AHEAD
                && let Some(next) = left.next()
            {
                let message = Message::Binary(next.to_vec().into());
                self.socket.send(message).await.map_err(other)?;
                self.sent += next.len() as u64;
            }
            // Only for a moment while there is more to type: the device's
            // word that it has taken some is nothing that is shown.
            let wait = if left.peek().is_some() {
                Duration::from_millis(5)
            } else {
                until.saturating_duration_since(tokio::time::Instant::now())
            };
            if let Some(data) = self.shown(wait).await?
                && take(&data)
            {
                return Ok(());
            }
            if let Some(reason) = &self.ended {
                return Err(other(format!("the terminal ended: {reason}")));
            }
            if tokio::time::Instant::now() >= until {
                return Err(other("what was expected is not shown in time"));
            }
        }
    }
}
