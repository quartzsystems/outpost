// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Simulated agents: devices that enroll and connect as real ones do, without
//! a machine behind them. For the server's tests and the load test, so they
//! speak plain `http://` only and let their caller see, and break, each step.

pub mod browser;
pub mod remote;

use std::{fmt, time::Duration};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use signing::{Command, Handshake, Key, PublicKey, Purpose, Role};
use tokio::{net::TcpStream, time::Instant};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message};
use wire::{
    AgentMessage, CommandKeyTrusted, Communicator, HANDSHAKE_LIMIT, HEARTBEAT_EVERY, Heartbeat,
    Hello, JobContent, JobContents, Message as _, Policy, ServerMessage, TerminalRequest,
    TerminalTicket, Welcome, server_message::Body,
};

/// Why a simulated step failed.
#[derive(Debug)]
pub enum Error {
    /// The server said no to an enrollment: its status and `code`.
    Refused(u16, String),
    /// The server closed the connection, with this code (0: without one).
    Closed(u16),
    Other(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(status, code) => write!(f, "refused with {status} {code}"),
            Self::Closed(code) => write!(f, "closed with {code}"),
            Self::Other(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for Error {}

fn other(e: impl fmt::Display) -> Error {
    Error::Other(e.to_string())
}

/// An enrolled device.
pub struct Device {
    /// Where the server listens, such as `http://127.0.0.1:8090`.
    pub server: String,
    /// The name it is reached by, as its agents sign it.
    pub host: String,
    pub id: String,
    pub key: Key,
    /// What signs its commands, as the server said when it enrolled.
    pub command_key: PublicKey,
    /// The version its agents claim.
    pub version: String,
    /// What its clock says instead of the right time.
    pub clock_ms: Option<i64>,
}

/// What a device says about itself when it enrolls.
#[derive(Debug, Clone)]
pub struct Machine {
    /// 64 hexadecimal digits.
    pub machine_id: String,
    pub facts: Value,
}

impl Machine {
    /// Machine number `n`, always the same.
    pub fn number(n: u32) -> Self {
        Self {
            machine_id: format!("{n:064x}"),
            facts: json!({
                "host_name": format!("sim-{n:05}"),
                "os_family": "linux",
                "os_name": "Simulated Linux",
                "os_version": "1",
                "arch": "x86_64",
                "device_type": if n.is_multiple_of(4) { "server" } else { "desktop" },
                "is_virtual": true,
            }),
        }
    }

    /// The same with Windows, whose updates are managed.
    pub fn windows(n: u32) -> Self {
        let mut machine = Self::number(n);
        machine.facts["os_family"] = "windows".into();
        machine.facts["os_name"] = "Simulated Windows".into();
        machine
    }
}

impl Device {
    /// Enrolls a machine with a new key.
    pub async fn enroll(server: &str, token: &str, machine: &Machine) -> Result<Self, Error> {
        let key = Key::generate().map_err(other)?;
        Self::enroll_with(server, token, machine, key).await
    }

    pub async fn enroll_with(
        server: &str,
        token: &str,
        machine: &Machine,
        key: Key,
    ) -> Result<Self, Error> {
        let url = format!("{server}/api/v1/rmm/enroll");
        let body = json!({
            "token": token,
            "public_key": key.public().to_string(),
            "machine_id": machine.machine_id,
            "facts": machine.facts,
        });
        let answer = tokio::task::spawn_blocking(move || post(&url, &body.to_string()))
            .await
            .map_err(other)??;
        let host = answer["server_url"].as_str().unwrap_or(server);
        Ok(Self {
            host: signing::host_of(host).ok_or_else(|| other("no host in the server URL"))?,
            server: server.to_owned(),
            id: answer["device_id"]
                .as_str()
                .ok_or_else(|| other("no device id in the answer"))?
                .to_owned(),
            key,
            command_key: answer["command_key"]
                .as_str()
                .ok_or_else(|| other("no command key in the answer"))
                .and_then(|k| PublicKey::from_base64(k).map_err(other))?,
            version: "0.1.0".to_owned(),
            clock_ms: None,
        })
    }

    /// Connects one of its agents and completes the handshake.
    pub async fn connect(&self, role: Role) -> Result<Connection, Error> {
        let (mut connection, nonce) = Connection::open(&self.server, role).await?;
        let hello = self.hello(role, &nonce)?;
        connection.send(hello).await?;
        match connection.next_within(HANDSHAKE_LIMIT).await? {
            Body::Welcome(welcome) => {
                connection.welcome = welcome;
            }
            _ => return Err(other("the server did not answer with a welcome")),
        }
        match connection.next_within(HANDSHAKE_LIMIT).await? {
            Body::Policy(policy) => {
                connection.policy = policy;
                Ok(connection)
            }
            _ => Err(other("the server did not send a policy")),
        }
    }

    /// Checks a terminal's ticket as a real device does.
    pub fn verify_ticket(&self, ticket: &TerminalTicket) -> Result<TerminalRequest, Error> {
        Command {
            purpose: Purpose::Terminal,
            device_id: &self.id,
            id: &ticket.session_id,
            expires_at: ticket.expires_at,
            content: &ticket.request,
        }
        .verify(
            &self.command_key,
            &ticket.signature,
            self.clock_ms.unwrap_or_else(now_ms) / 1000,
        )
        .map_err(other)?;
        TerminalRequest::decode(&*ticket.request).map_err(other)
    }

    /// Opens a terminal's own connection and presents its ticket.
    pub async fn connect_terminal(&self, ticket: TerminalTicket) -> Result<Connection, Error> {
        let (mut connection, nonce) = Connection::open(&self.server, Role::Terminal).await?;
        connection.send(self.hello(Role::Terminal, &nonce)?).await?;
        match connection.next_within(HANDSHAKE_LIMIT).await? {
            Body::Welcome(_) => {}
            _ => return Err(other("the server did not answer with a welcome")),
        }
        connection.send(ticket).await?;
        Ok(connection)
    }

    /// The answer to a challenge, for tests to send changed or elsewhere.
    pub fn hello(&self, role: Role, nonce: &[u8]) -> Result<Hello, Error> {
        let signature = Handshake {
            challenge: nonce,
            device_id: &self.id,
            role,
            host: &self.host,
        }
        .sign(&self.key);
        Ok(Hello {
            device_id: self.id.clone(),
            version: self.version.clone(),
            host: self.host.clone(),
            signature: signature.to_vec(),
            clock_ms: self.clock_ms.unwrap_or_else(now_ms),
        })
    }
}

/// A job as a device got it, signed by its server.
#[derive(Debug, Clone)]
pub struct Received {
    pub run_id: String,
    pub content: JobContent,
}

impl Received {
    pub fn value(&self, name: &str) -> Option<&str> {
        let variable = self.content.variables.iter().find(|v| v.name == name);
        variable.map(|v| v.value.as_str())
    }
}

impl Device {
    /// Checks a whole job as a real device does before it does anything.
    pub fn verify(&self, contents: &JobContents) -> Result<Received, Error> {
        let content = contents.whole().ok_or_else(|| other("not all of it"))?;
        Command {
            purpose: Purpose::Job,
            device_id: &self.id,
            id: &contents.job.run_id,
            expires_at: contents.job.expires_at,
            content,
        }
        .verify(
            &self.command_key,
            &contents.job.signature,
            self.clock_ms.unwrap_or_else(now_ms) / 1000,
        )
        .map_err(other)?;
        Ok(Received {
            run_id: contents.job.run_id.clone(),
            content: JobContent::decode(content).map_err(other)?,
        })
    }

    /// Connects `outpost-agent`, and says whose commands it takes.
    pub async fn connect_ready(&self) -> Result<Connection, Error> {
        let mut connection = self.connect(Role::Rmm).await?;
        connection
            .send(CommandKeyTrusted {
                public_key: self.command_key.to_bytes().to_vec(),
            })
            .await?;
        Ok(connection)
    }
}

/// The time, in milliseconds since 1970.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(0))
}

fn post(url: &str, body: &str) -> Result<Value, Error> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .into();
    let mut res = agent
        .post(url)
        .header("content-type", "application/json")
        .send(body)
        .map_err(other)?;
    let text = res.body_mut().read_to_string().map_err(other)?;
    let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if res.status().is_success() {
        Ok(value)
    } else {
        let code = value["code"].as_str().unwrap_or_default().to_owned();
        Err(Error::Refused(res.status().as_u16(), code))
    }
}

/// An agent's open connection.
pub struct Connection {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    /// What the server said once it was satisfied.
    pub welcome: Welcome,
    /// The policy it sent next.
    pub policy: Policy,
    /// What it said last of what the device shows. It says so whenever it
    /// likes: `next` keeps it here, and returns what comes after it.
    pub communicator: Option<Communicator>,
}

impl Connection {
    /// Opens a connection and waits for the challenge, without answering it.
    pub async fn open(server: &str, role: Role) -> Result<(Self, Vec<u8>), Error> {
        let url = server.replacen("http://", "ws://", 1) + role.path();
        let (socket, _) = tokio_tungstenite::connect_async(url).await.map_err(other)?;
        let mut connection = Self {
            socket,
            welcome: Welcome::default(),
            policy: Policy::default(),
            communicator: None,
        };
        match connection.next_within(HANDSHAKE_LIMIT).await? {
            Body::Challenge(c) => Ok((connection, c.nonce)),
            _ => Err(other("the server did not begin with a challenge")),
        }
    }

    pub async fn send(&mut self, message: impl Into<AgentMessage>) -> Result<(), Error> {
        self.send_raw(message.into().to_frame()).await
    }

    pub async fn send_raw(&mut self, frame: Vec<u8>) -> Result<(), Error> {
        self.socket
            .send(Message::Binary(frame.into()))
            .await
            .map_err(other)
    }

    /// The next thing the server says.
    pub async fn next(&mut self) -> Result<Body, Error> {
        loop {
            match self.socket.next().await {
                Some(Ok(Message::Binary(frame))) => {
                    match ServerMessage::from_frame(&frame).map_err(other)? {
                        Some(Body::Communicator(c)) => self.communicator = Some(c),
                        Some(body) => return Ok(body),
                        None => {}
                    }
                }
                Some(Ok(Message::Close(frame))) => {
                    return Err(Error::Closed(frame.map_or(0, |f| f.code.into())));
                }
                Some(Ok(_)) => {}
                Some(Err(e)) => return Err(other(e)),
                None => return Err(Error::Closed(0)),
            }
        }
    }

    pub async fn next_within(&mut self, limit: Duration) -> Result<Body, Error> {
        tokio::time::timeout(limit, self.next())
            .await
            .map_err(|_| other("the server said nothing in time"))?
    }

    /// Waits until the device is to show what `ok` says. Other messages are
    /// skipped.
    pub async fn shows(
        &mut self,
        limit: Duration,
        ok: impl Fn(&Communicator) -> bool,
    ) -> Result<Communicator, Error> {
        let until = Instant::now() + limit;
        loop {
            if let Some(c) = self.communicator.as_ref().filter(|c| ok(c)) {
                return Ok(c.clone());
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(other("the server did not say so in time"));
            }
            // In short turns: what is kept ends no call of `next`.
            let turn = left.min(Duration::from_millis(20));
            if let Ok(Err(e)) = tokio::time::timeout(turn, self.next()).await {
                return Err(e);
            }
        }
    }

    /// The next job for this device, which must come within `limit`. Other
    /// messages are skipped.
    pub async fn next_job(&mut self, device: &Device, limit: Duration) -> Result<Received, Error> {
        let until = Instant::now() + limit;
        let mut coming: Option<JobContents> = None;
        loop {
            match self.next_within(until - Instant::now()).await? {
                Body::Job(job) => coming = JobContents::new(job),
                Body::JobPart(part) if !coming.as_mut().is_some_and(|c| c.add(&part)) => {
                    return Err(other("a part that does not fit"));
                }
                _ => {}
            }
            if let Some(c) = coming.as_ref().filter(|c| c.whole().is_some()) {
                return device.verify(c);
            }
        }
    }

    /// Keeps the connection alive as an agent does until `until`, or until it
    /// ends, which is an error.
    pub async fn stay(&mut self, until: Instant) -> Result<(), Error> {
        let mut heartbeat = tokio::time::interval(HEARTBEAT_EVERY);
        heartbeat.tick().await;
        let mut heard = Instant::now();
        loop {
            tokio::select! {
                body = self.next() => {
                    body?;
                    heard = Instant::now();
                }
                _ = heartbeat.tick() => self.send(Heartbeat {}).await?,
                () = tokio::time::sleep_until(heard + wire::SILENCE_LIMIT) => {
                    return Err(other("the server fell silent"));
                }
                () = tokio::time::sleep_until(until) => return Ok(()),
            }
        }
    }

    /// Says goodbye.
    pub async fn close(mut self) {
        let _ = self.socket.close(None).await;
    }
}

/// The updates of a simulated device.
pub mod updates {
    use super::{Device, Error, now_ms, other};
    use signing::{Command, Purpose};
    use wire::{
        DeviceUpdate, Message as _, UpdateClassification, UpdateDetails, UpdatePolicy,
        UpdatePolicyContent, UpdateRef, UpdateReportPart, device_update::State,
    };

    /// So many to one part, which keeps it small enough.
    const TO_A_PART: usize = 200;

    /// Update number `n`, everywhere the same.
    pub fn details(n: u32, classification: UpdateClassification) -> UpdateDetails {
        UpdateDetails {
            update: Some(UpdateRef {
                id: format!("00000000-0000-4000-8000-{n:012x}"),
                revision: 1,
            }),
            kb: 5_000_000 + n.cast_signed(),
            title: format!("Simulated update {n}"),
            classification: classification.into(),
            severity: ["Critical", "Important", ""][(n % 3) as usize].into(),
            released_at: 1_790_000_000,
            size_bytes: 1 << 20,
            needs_restart: false,
            support_url: format!("https://support.example.com/{n}"),
        }
    }

    pub fn update(details: UpdateDetails, state: State) -> DeviceUpdate {
        DeviceUpdate {
            details: Some(details),
            state: state.into(),
        }
    }

    /// Everything a device needs and has, as it is sent: each part names the
    /// hash of all of it.
    pub fn report(updates: &[DeviceUpdate]) -> Vec<UpdateReportPart> {
        let mut bytes = Vec::new();
        for u in updates {
            bytes.extend(u.encode_length_delimited_to_vec());
        }
        let sha256 = signing::sha256(&bytes).to_vec();
        let count = updates.len().div_ceil(TO_A_PART).max(1);
        (0..count)
            .map(|i| UpdateReportPart {
                sha256: sha256.clone(),
                index: u32::try_from(i).unwrap_or(u32::MAX),
                last: i + 1 == count,
                updates: updates
                    .iter()
                    .skip(i * TO_A_PART)
                    .take(TO_A_PART)
                    .cloned()
                    .collect(),
            })
            .collect()
    }

    impl Device {
        /// Checks an update policy as a real device does.
        pub fn verify_updates(&self, sent: &UpdatePolicy) -> Result<UpdatePolicyContent, Error> {
            Command {
                purpose: Purpose::UpdatePolicy,
                device_id: &self.id,
                id: &sent.version.to_string(),
                expires_at: sent.expires_at,
                content: &sent.content,
            }
            .verify(
                &self.command_key,
                &sent.signature,
                self.clock_ms.unwrap_or_else(now_ms) / 1000,
            )
            .map_err(other)?;
            UpdatePolicyContent::decode(&*sent.content).map_err(other)
        }
    }
}
