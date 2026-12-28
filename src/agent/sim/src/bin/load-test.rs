// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Many simulated devices against one server, to check the targets it is
//! built for. Fails if one is missed.
//!
//! ```text
//! load-test SERVER EMAIL [AGENTS] [SECONDS]
//! ```
//!
//! SERVER is a fresh instance on plain `http://`, EMAIL its administrator, whose
//! password is in `OUTPOST_PASSWORD`. AGENTS (2000) stay for SECONDS (300).

use std::{
    collections::HashMap,
    error::Error,
    io::{BufRead, BufReader},
    process::ExitCode,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use serde_json::{Value, json};
use signing::Role;
use sim::{Connection, Device, Machine};
use tokio::{sync::Semaphore, task::JoinSet, time::Instant};

type Outcome<T> = Result<T, Box<dyn Error + Send + Sync>>;

const ALL_CONNECTED: Duration = Duration::from_secs(60);
const SHOWN_ONLINE: Duration = Duration::from_secs(2);
const SHOWN_OFFLINE: Duration = Duration::from_secs(30);
/// How many of them fall silent at the end.
const SILENT: usize = 50;
/// Connections being opened at once. Real agents wait a random time first.
const OPENING: usize = 200;

/// The administrator's session.
#[derive(Clone)]
struct Admin {
    server: String,
    cookie: String,
    csrf: String,
    http: ureq::Agent,
}

impl Admin {
    fn sign_in(server: &str, email: &str, password: &str) -> Outcome<Self> {
        let http: ureq::Agent = ureq::Agent::config_builder().build().into();
        let mut res = http
            .post(format!("{server}/api/v1/auth/login"))
            .header("content-type", "application/json")
            .send(json!({ "email": email, "password": password }).to_string())?;
        let cookie = res
            .headers()
            .get("set-cookie")
            .and_then(|v| v.to_str().ok()?.split(';').next())
            .ok_or("no session cookie")?
            .to_owned();
        let body: Value = serde_json::from_str(&res.body_mut().read_to_string()?)?;
        Ok(Self {
            server: server.to_owned(),
            cookie,
            csrf: body["csrf_token"]
                .as_str()
                .ok_or("no CSRF token")?
                .to_owned(),
            http,
        })
    }

    fn send(&self, method: &str, path: &str, body: &Value) -> Outcome<Value> {
        let url = format!("{}/api/v1{path}", self.server);
        let request = match method {
            "PUT" => self.http.put(url),
            _ => self.http.post(url),
        };
        let mut res = request
            .header("content-type", "application/json")
            .header("cookie", &self.cookie)
            .header("x-csrf-token", &self.csrf)
            .send(body.to_string())
            .map_err(|e| format!("{method} {path}: {e}"))?;
        Ok(serde_json::from_str(&res.body_mut().read_to_string()?).unwrap_or(Value::Null))
    }

    /// A token that enrolls devices into a new company.
    fn token(&self) -> Outcome<String> {
        let site_url = json!({ "radius": "md", "site_url": "https://outpost.load.test" });
        self.send("PUT", "/settings/branding", &site_url)?;
        let company = self.send("POST", "/companies", &json!({ "name": "Load test" }))?;
        let company = company["id"].as_str().ok_or("no company id")?.to_owned();
        let site = json!({ "name": "Site", "address_1": "1 Main St" });
        let site = self.send("POST", &format!("/companies/{company}/sites"), &site)?;
        let token = json!({ "company_id": company, "site_id": site["id"] });
        let token = self.send("POST", "/rmm/enrollment-tokens", &token)?;
        token["installers"][0]["download_url"]
            .as_str()
            .and_then(|url| url.split_once("token="))
            .map(|(_, token)| token.to_owned())
            .ok_or_else(|| "no token in the download link".into())
    }
}

/// When the event stream last said a device came online or went offline.
#[derive(Default)]
struct Seen {
    online: HashMap<String, Instant>,
    offline: HashMap<String, Instant>,
    /// Times the stream began or lost events.
    resets: u32,
}

/// Follows the event stream as the web UI does, on a thread of its own.
fn watch(admin: Admin) -> Outcome<Arc<Mutex<Seen>>> {
    let seen = Arc::new(Mutex::new(Seen::default()));
    let into = seen.clone();
    let res = admin
        .http
        .get(format!("{}/api/v1/rmm/events", admin.server))
        .header("cookie", &admin.cookie)
        .call()?;
    std::thread::spawn(move || {
        for line in BufReader::new(res.into_body().into_reader()).lines() {
            let Ok(line) = line else { break };
            let Some(data) = line.strip_prefix("data:") else {
                continue;
            };
            let event: Value = serde_json::from_str(data.trim()).unwrap_or(Value::Null);
            let now = Instant::now();
            let mut seen = into.lock().unwrap_or_else(PoisonError::into_inner);
            match event["type"].as_str() {
                Some("reset") => seen.resets += 1,
                Some("status") => {
                    let id = event["device_id"].as_str().unwrap_or_default().to_owned();
                    if event["online"] == true {
                        seen.online.insert(id, now);
                    } else {
                        seen.offline.insert(id, now);
                    }
                }
                _ => {}
            }
        }
    });
    Ok(seen)
}

/// The longest of `times`, and how many devices have none.
fn longest(since: &[(String, Instant)], seen: &HashMap<String, Instant>) -> (Duration, usize) {
    let mut worst = Duration::ZERO;
    let mut missing = 0;
    for (id, from) in since {
        match seen.get(id) {
            Some(at) => worst = worst.max(at.saturating_duration_since(*from)),
            None => missing += 1,
        }
    }
    (worst, missing)
}

/// Prints one result; true if the target was met.
fn check(what: &str, met: bool, measured: &str) -> bool {
    println!("{} {what}: {measured}", if met { "ok  " } else { "MISS" });
    met
}

async fn enroll(server: &str, token: &str, count: u32) -> Outcome<Vec<Device>> {
    let slots = Arc::new(Semaphore::new(32));
    let mut tasks = JoinSet::new();
    for n in 0..count {
        let (server, token, slots) = (server.to_owned(), token.to_owned(), slots.clone());
        tasks.spawn(async move {
            let _slot = slots.acquire_owned().await;
            Device::enroll(&server, &token, &Machine::number(n)).await
        });
    }
    let mut devices = Vec::new();
    while let Some(device) = tasks.join_next().await {
        devices.push(device??);
    }
    Ok(devices)
}

async fn run() -> Outcome<bool> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let (server, email) = match &arguments[..] {
        [server, email, ..] => (server.clone(), email.clone()),
        _ => return Err("usage: load-test SERVER EMAIL [AGENTS] [SECONDS]".into()),
    };
    let count: u32 = arguments.get(2).map_or(Ok(2000), |s| s.parse())?;
    let stay = Duration::from_secs(arguments.get(3).map_or(Ok(300), |s| s.parse())?);
    let password = std::env::var("OUTPOST_PASSWORD")?;

    let (token, seen) = {
        let server = server.clone();
        tokio::task::spawn_blocking(move || -> Outcome<_> {
            let admin = Admin::sign_in(&server, &email, &password)?;
            Ok((admin.token()?, watch(admin)?))
        })
        .await??
    };
    let began = Instant::now();
    let devices = enroll(&server, &token, count).await?;
    println!("     enrolled {count} devices in {:.1?}", began.elapsed());

    // Connect them all.
    let slots = Arc::new(Semaphore::new(OPENING));
    let mut tasks = JoinSet::new();
    let began = Instant::now();
    for device in devices {
        let slots = slots.clone();
        tasks.spawn(async move {
            let slot = slots.acquire_owned().await;
            let connection = device.connect(Role::Rmm).await;
            drop(slot);
            (device.id, connection, Instant::now())
        });
    }
    let mut connected: Vec<(String, Connection)> = Vec::new();
    let mut welcomed = Vec::new();
    let mut refused = Vec::new();
    // Each stays from the moment it is connected.
    while let Some(done) = tasks.join_next().await {
        let (id, connection, at) = done?;
        match connection {
            Ok(connection) => {
                welcomed.push((id.clone(), at));
                connected.push((id, connection));
            }
            Err(e) => refused.push(e.to_string()),
        }
    }
    let took = began.elapsed();
    let mut met = check(
        "all connected within 60 s",
        refused.is_empty() && took <= ALL_CONNECTED,
        &format!("{} of {count} in {took:.1?}", connected.len()),
    );
    if let Some(e) = refused.first() {
        println!("     the first failure: {e}");
    }

    // Stay, all of them; then some fall silent without closing.
    let until = Instant::now() + stay;
    let mut tasks = JoinSet::new();
    for (id, mut connection) in connected {
        tasks.spawn(async move {
            let stayed = connection.stay(until).await;
            (id, connection, stayed)
        });
    }
    tokio::time::sleep(SHOWN_ONLINE).await;
    {
        let seen = seen.lock().unwrap_or_else(PoisonError::into_inner);
        let (worst, missing) = longest(&welcomed, &seen.online);
        met &= check(
            "shown online within 2 s of the handshake",
            missing == 0 && worst <= SHOWN_ONLINE && seen.resets == 1,
            &format!(
                "{worst:.1?} at most, {missing} not shown, {} gaps",
                seen.resets.saturating_sub(1)
            ),
        );
    }

    let mut left = Vec::new();
    let mut lost = Vec::new();
    while let Some(done) = tasks.join_next().await {
        let (id, connection, stayed) = done?;
        match stayed {
            Ok(()) => left.push((id, connection)),
            Err(e) => lost.push(e.to_string()),
        }
    }
    met &= check(
        &format!("stayed connected for {} s", stay.as_secs()),
        lost.is_empty(),
        &format!("{} lost", lost.len()),
    );
    if let Some(e) = lost.first() {
        println!("     the first failure: {e}");
    }

    // The silent ones keep their sockets open and say nothing; the others
    // carry on, so the server is as busy as before.
    let silent = left.split_off(left.len().saturating_sub(SILENT));
    let fell_silent: Vec<_> = silent
        .iter()
        .map(|(id, _)| (id.clone(), Instant::now()))
        .collect();
    let until = Instant::now() + SHOWN_OFFLINE + Duration::from_secs(1);
    let mut others = JoinSet::new();
    for (_, mut connection) in left {
        others.spawn(async move { connection.stay(until).await.is_ok() });
    }
    let mut also_lost = 0;
    while let Some(stayed) = others.join_next().await {
        also_lost += usize::from(!stayed?);
    }
    tokio::time::sleep_until(until).await;
    {
        let seen = seen.lock().unwrap_or_else(PoisonError::into_inner);
        let (worst, missing) = longest(&fell_silent, &seen.offline);
        met &= check(
            "shown offline within 30 s of falling silent",
            missing == 0 && worst <= SHOWN_OFFLINE && also_lost == 0,
            &format!("{worst:.1?} at most, {missing} not shown, {also_lost} others lost"),
        );
    }
    drop(silent);
    Ok(met)
}

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => {
            eprintln!("load-test: a target was missed");
            ExitCode::FAILURE
        }
        Err(e) => {
            eprintln!("load-test: {e}");
            ExitCode::FAILURE
        }
    }
}
