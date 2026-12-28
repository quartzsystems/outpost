// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A mail server to send to.

use std::time::Duration;

use axum::http::{Method, StatusCode};
use serde_json::json;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    sync::mpsc,
};

use super::{Session, TestApp, bed::SITE_URL};

/// Listens for SMTP on a free port and hands over each message's data.
pub async fn mail_server() -> (u16, mpsc::UnboundedReceiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        loop {
            let Ok((socket, _)) = listener.accept().await else {
                return;
            };
            let tx = tx.clone();
            tokio::spawn(async move {
                let (read, mut write) = socket.into_split();
                let mut lines = BufReader::new(read).lines();
                write.write_all(b"220 test ESMTP\r\n").await.unwrap();
                let mut data: Option<String> = None;
                while let Ok(Some(line)) = lines.next_line().await {
                    if let Some(d) = data.as_mut() {
                        if line == "." {
                            tx.send(data.take().unwrap()).unwrap();
                            write.write_all(b"250 queued\r\n").await.unwrap();
                        } else {
                            d.push_str(&line);
                            d.push('\n');
                        }
                        continue;
                    }
                    let verb = line.get(..4).unwrap_or("").to_ascii_uppercase();
                    let reply: &[u8] = match verb.as_str() {
                        "EHLO" => b"250-test\r\n250 8BITMIME\r\n",
                        "DATA" => {
                            data = Some(String::new());
                            b"354 go ahead\r\n"
                        }
                        "QUIT" => {
                            write.write_all(b"221 bye\r\n").await.unwrap();
                            return;
                        }
                        _ => b"250 ok\r\n",
                    };
                    write.write_all(reply).await.unwrap();
                }
            });
        }
    });
    (port, rx)
}

/// The next message, with quoted-printable line breaks joined.
pub async fn next_mail(rx: &mut mpsc::UnboundedReceiver<String>) -> String {
    let raw = tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .expect("no e-mail came")
        .unwrap();
    raw.replace("=\n", "").replace("=3D", "=")
}

/// Has the app send its e-mail there.
pub async fn set_up(app: &TestApp, admin: &Session, port: u16) {
    let res = app
        .send(
            Method::PUT,
            "/api/v1/settings/branding",
            Some(json!({ "radius": "xs", "site_url": SITE_URL })),
            admin,
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    let res = app
        .send(
            Method::PUT,
            "/api/v1/settings/email",
            Some(json!({
                "enabled": true,
                "host": "127.0.0.1",
                "port": port,
                "security": "none",
                "auth": "none",
                "from_address": "outpost@example.com",
                "from_name": "Outpost",
            })),
            admin,
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json());
}
