// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The agent's connection against a server that misbehaves on cue.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use link::{Event, Identity, Link, Outbox, Queues};
use signing::{Handshake, Key, Role};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{mpsc, watch},
    time::timeout,
};
use tokio_tungstenite::{
    WebSocketStream, accept_async,
    tungstenite::{Message, protocol::CloseFrame},
};
use wire::{AgentMessage, ServerMessage, UpdateProblem, Welcome, agent_message::Body, close};

struct Server {
    listener: TcpListener,
    url: String,
    host: String,
}

type Socket = WebSocketStream<TcpStream>;

impl Server {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let host = listener.local_addr().unwrap().to_string();
        Self {
            listener,
            url: format!("http://{host}"),
            host,
        }
    }

    /// Accepts one agent, checking its proof.
    async fn accept(&self, key: &Key, server_url: &str) -> Socket {
        let (stream, _) = timeout(Duration::from_secs(10), self.listener.accept())
            .await
            .expect("the agent connects")
            .unwrap();
        let mut socket = accept_async(stream).await.unwrap();
        let nonce = signing::challenge().unwrap();
        say(
            &mut socket,
            wire::Challenge {
                nonce: nonce.to_vec(),
            },
        )
        .await;
        let Some(Body::Hello(hello)) = hear(&mut socket).await else {
            panic!("no hello");
        };
        assert_eq!(hello.host, self.host);
        Handshake {
            challenge: &nonce,
            device_id: "device",
            role: Role::Rmm,
            host: &self.host,
        }
        .verify(&key.public(), &hello.signature)
        .unwrap();
        say(
            &mut socket,
            Welcome {
                server_url: server_url.into(),
                ..Welcome::default()
            },
        )
        .await;
        socket
    }
}

async fn say(socket: &mut Socket, message: impl Into<ServerMessage>) {
    let frame = Message::Binary(message.into().to_frame().into());
    socket.send(frame).await.unwrap();
}

/// The agent's next message; `None` when it is gone.
async fn hear(socket: &mut Socket) -> Option<Body> {
    loop {
        let next = timeout(Duration::from_secs(15), socket.next())
            .await
            .expect("the agent says something");
        match next {
            Some(Ok(Message::Binary(frame))) => return AgentMessage::from_frame(&frame).unwrap(),
            Some(Ok(Message::Close(_)) | Err(_)) | None => return None,
            Some(Ok(_)) => {}
        }
    }
}

struct Agent {
    key: Key,
    outbox: Outbox,
    events: mpsc::UnboundedReceiver<Event>,
    file: std::path::PathBuf,
    _dir: tempfile::TempDir,
    _stop: watch::Sender<bool>,
}

fn agent(server_url: &str) -> Agent {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("device.toml");
    let key = Key::generate().unwrap();
    Identity {
        server_url: server_url.into(),
        device_id: "device".into(),
        key: Key::from_base64(&key.to_base64()).unwrap(),
        command_key: None,
    }
    .save(&file)
    .unwrap();
    let outbox = Outbox::default();
    let (events, receiver) = mpsc::unbounded_channel();
    let (stop, stopped) = watch::channel(false);
    let link = Link {
        role: Role::Rmm,
        version: "0.1.0".into(),
        identity_file: file.clone(),
        outbox: outbox.clone(),
        queues: Some(Queues::open(dir.path())),
        events,
    };
    tokio::spawn(link.run(stopped));
    Agent {
        key,
        outbox,
        events: receiver,
        file,
        _dir: dir,
        _stop: stop,
    }
}

fn problem(version: &str) -> UpdateProblem {
    UpdateProblem {
        version: version.into(),
        ..UpdateProblem::default()
    }
}

#[tokio::test]
async fn it_comes_back_and_says_what_it_could_not_say() {
    let server = Server::start().await;
    let mut agent = agent(&server.url);
    agent.outbox.push(problem("1.0.0"));
    let mut socket = server.accept(&agent.key, "").await;
    assert_eq!(
        hear(&mut socket).await,
        Some(Body::UpdateProblem(problem("1.0.0")))
    );
    assert!(matches!(
        agent.events.recv().await,
        Some(Event::Connected(_))
    ));

    drop(socket);
    assert_eq!(agent.events.recv().await, Some(Event::Disconnected));
    agent.outbox.push(problem("2.0.0"));
    let mut socket = server.accept(&agent.key, "").await;
    assert_eq!(
        hear(&mut socket).await,
        Some(Body::UpdateProblem(problem("2.0.0")))
    );
    // Idle from here: a heartbeat within 10 seconds or so.
    assert!(matches!(hear(&mut socket).await, Some(Body::Heartbeat(_))));
}

/// What is not passed on is lost without a word.
#[tokio::test]
async fn orders_are_passed_on() {
    use wire::server_message::Body as Said;

    let server = Server::start().await;
    let mut agent = agent(&server.url);
    let mut socket = server.accept(&agent.key, "").await;
    assert!(matches!(
        agent.events.recv().await,
        Some(Event::Connected(_))
    ));
    let orders = [
        Said::Job(wire::Job::default()),
        Said::OpenRemoteSession(wire::OpenRemoteSession::default()),
        Said::ForgetStored(wire::ForgetStored::default()),
        Said::Uninstall(wire::Uninstall::default()),
        Said::CancelUninstall(wire::CancelUninstall::default()),
        Said::Communicator(wire::Communicator::default()),
    ];
    for order in orders {
        let body = Some(order.clone());
        say(&mut socket, ServerMessage { body }).await;
        let passed = timeout(Duration::from_secs(5), agent.events.recv()).await;
        assert_eq!(
            passed.expect("it is passed on"),
            Some(Event::Message(order))
        );
    }
}

#[tokio::test]
async fn it_moves_to_a_new_address_only_once_that_works() {
    let old = Server::start().await;
    let new = Server::start().await;
    let nowhere = {
        let gone = Server::start().await;
        gone.url
    };
    let mut agent = agent(&old.url);
    let mut socket = old.accept(&agent.key, &nowhere).await;
    assert!(matches!(
        agent.events.recv().await,
        Some(Event::Connected(_))
    ));

    // An address that does not work changes nothing, nor does a plain one.
    for bad in [nowhere.as_str(), "http://outpost.example.com"] {
        let server_url = bad.to_owned();
        say(&mut socket, wire::ServerUrlChanged { server_url }).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(Identity::load(&agent.file).unwrap().server_url, old.url);
    assert!(agent.events.try_recv().is_err(), "still connected");

    // One that works takes over, though the server ends the old connection
    // the moment it accepts the new one.
    let server_url = new.url.clone();
    say(&mut socket, wire::ServerUrlChanged { server_url }).await;
    let ending = async {
        let (stream, _) = new.listener.accept().await.unwrap();
        let mut next = accept_async(stream).await.unwrap();
        socket
            .close(Some(CloseFrame {
                code: close::SUPERSEDED.into(),
                reason: "superseded".into(),
            }))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        say(&mut next, wire::Challenge { nonce: vec![1; 32] }).await;
        assert!(matches!(hear(&mut next).await, Some(Body::Hello(_))));
        say(&mut next, Welcome::default()).await;
        next
    };
    let _next = ending.await;
    assert!(matches!(
        agent.events.recv().await,
        Some(Event::Connected(_))
    ));
    assert_eq!(Identity::load(&agent.file).unwrap().server_url, new.url);
}
