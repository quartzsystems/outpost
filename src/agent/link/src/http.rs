// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The few plain requests agents make: enrolling and downloading.

use std::time::Duration;

use http_body_util::{BodyExt, Full};
use hyper::{
    Method, Request, StatusCode,
    body::{Bytes, Incoming},
    client::conn::http1,
    header,
};
use hyper_util::rt::TokioIo;
use tokio::time::timeout;

use crate::{
    Error,
    net::{Address, connect},
};

/// For the server to begin its answer, and between parts of it.
const LIMIT: Duration = Duration::from_secs(60);
/// The largest answer that is not a download.
const SMALL: usize = 1024 * 1024;

/// An answer whose body has not been read yet.
pub struct Answer {
    pub status: StatusCode,
    address: Address,
    body: Incoming,
}

impl Answer {
    /// The next part of the body; `None` at its end.
    pub async fn part(&mut self) -> Result<Option<Bytes>, Error> {
        loop {
            let frame = timeout(LIMIT, self.body.frame())
                .await
                .map_err(|_| self.address.timed_out())?;
            match frame {
                None => return Ok(None),
                Some(Err(e)) => return Err(self.address.protocol(e)),
                Some(Ok(frame)) => {
                    if let Ok(data) = frame.into_data() {
                        return Ok(Some(data));
                    }
                }
            }
        }
    }

    /// The whole body of a small answer.
    pub async fn bytes(mut self) -> Result<Vec<u8>, Error> {
        let mut all = Vec::new();
        while let Some(part) = self.part().await? {
            if all.len() + part.len() > SMALL {
                return Err(self.address.protocol("the answer is too long"));
            }
            all.extend_from_slice(&part);
        }
        Ok(all)
    }
}

async fn send(server_url: &str, request: Request<Full<Bytes>>) -> Result<Answer, Error> {
    let address = Address::parse(server_url)?;
    let stream = connect(&address).await?;
    let talk = async {
        let (mut sender, connection) = http1::handshake(TokioIo::new(stream)).await?;
        // Ends by itself once the body has been read or dropped.
        tokio::spawn(connection);
        sender.send_request(request).await
    };
    let answer = timeout(LIMIT, talk)
        .await
        .map_err(|_| address.timed_out())?
        .map_err(|e| address.protocol(e))?;
    Ok(Answer {
        status: answer.status(),
        body: answer.into_body(),
        address,
    })
}

fn request(
    server_url: &str,
    method: Method,
    path: &str,
    body: Option<String>,
) -> Result<Request<Full<Bytes>>, Error> {
    let address = Address::parse(server_url)?;
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, &address.authority)
        .header(header::USER_AGENT, "outpost-agent");
    if body.is_some() {
        request = request.header(header::CONTENT_TYPE, "application/json");
    }
    request
        .body(Full::from(body.unwrap_or_default()))
        .map_err(|e| address.protocol(e))
}

/// `path` begins with a slash.
pub async fn get(server_url: &str, path: &str) -> Result<Answer, Error> {
    send(server_url, request(server_url, Method::GET, path, None)?).await
}

pub async fn post(server_url: &str, path: &str, json: String) -> Result<Answer, Error> {
    send(
        server_url,
        request(server_url, Method::POST, path, Some(json))?,
    )
    .await
}
