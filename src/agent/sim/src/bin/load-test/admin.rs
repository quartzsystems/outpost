// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What the administrator's browser does.

use std::{
    collections::HashMap,
    io::{BufRead, BufReader},
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::{Value, json};
use sim::now_ms;
use tokio::time::Instant;

use crate::{Outcome, lock};

/// The administrator's session.
#[derive(Clone)]
pub struct Admin {
    server: String,
    cookie: String,
    csrf: String,
    http: ureq::Agent,
}

impl Admin {
    pub fn sign_in(server: &str, email: &str, password: &str) -> Outcome<Self> {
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

    pub fn cookie(&self) -> &str {
        &self.cookie
    }

    pub fn get(&self, path: &str) -> Outcome<Value> {
        let mut res = self
            .http
            .get(format!("{}/api/v1{path}", self.server))
            .header("cookie", &self.cookie)
            .call()
            .map_err(|e| format!("GET {path}: {e}"))?;
        Ok(serde_json::from_str(&res.body_mut().read_to_string()?)?)
    }

    pub fn send(&self, method: &str, path: &str, body: &Value) -> Outcome<Value> {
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

    /// Has the Default policy raise an alert for servers away this long.
    pub fn offline_after(&self, minutes: u64) -> Outcome<()> {
        let policies = self.get("/rmm/policies")?;
        let usual = policies["items"]
            .as_array()
            .and_then(|all| all.iter().find(|p| p["is_default"] == true))
            .ok_or("no default policy")?;
        let mut monitoring = usual["monitoring"].clone();
        for check in monitoring["checks"].as_array_mut().ok_or("no checks")? {
            if check["kind"] == "offline" {
                check["minutes"] = minutes.into();
            }
        }
        let body = json!({
            "name": usual["name"],
            "description": usual["description"],
            "monitoring": monitoring,
            "remote_access": usual["remote_access"],
            "kind": usual["kind"],
            "scripts": usual["scripts"],
            "terminal": usual["terminal"],
        });
        let id = usual["id"].as_str().ok_or("no policy id")?;
        self.send("PUT", &format!("/rmm/policies/{id}"), &body)?;
        Ok(())
    }

    /// How many alerts are `open` or `closed`.
    pub fn alerts(&self, status: &str) -> Outcome<u64> {
        let page = self.get(&format!("/rmm/alerts?status={status}&limit=1"))?;
        page["total"].as_u64().ok_or_else(|| "no total".into())
    }

    /// A token that enrolls devices into a new company.
    pub fn token(&self) -> Outcome<String> {
        self.place().map(|(token, _)| token)
    }

    /// The same, with the id of the site they are in.
    pub fn place(&self) -> Outcome<(String, String)> {
        let site_url = json!({ "radius": "md", "site_url": "https://outpost.load.test" });
        self.send("PUT", "/settings/branding", &site_url)?;
        let company = self.send("POST", "/companies", &json!({ "name": "Load test" }))?;
        let company = company["id"].as_str().ok_or("no company id")?.to_owned();
        let site = json!({ "name": "Site", "address_1": "1 Main St" });
        let site = self.send("POST", &format!("/companies/{company}/sites"), &site)?;
        let site = site["id"].as_str().ok_or("no site id")?.to_owned();
        let token = json!({ "company_id": company, "site_id": site });
        let token = self.send("POST", "/rmm/enrollment-tokens", &token)?;
        token["installers"][0]["download_url"]
            .as_str()
            .and_then(|url| url.split_once("token="))
            .map(|(_, token)| (token.to_owned(), site))
            .ok_or_else(|| "no token in the download link".into())
    }

    /// Opens the event stream as the web UI does, and hands each event to
    /// `take` on a thread of its own.
    fn follow(&self, mut take: impl FnMut(Value) + Send + 'static) -> Outcome<()> {
        let res = self
            .http
            .get(format!("{}/api/v1/rmm/events", self.server))
            .header("cookie", &self.cookie)
            .call()?;
        std::thread::spawn(move || {
            for line in BufReader::new(res.into_body().into_reader()).lines() {
                let Ok(line) = line else { break };
                if let Some(data) = line.strip_prefix("data:") {
                    take(serde_json::from_str(data.trim()).unwrap_or(Value::Null));
                }
            }
        });
        Ok(())
    }

    /// Follows what happens to devices and their alerts.
    pub fn watch(&self) -> Outcome<Arc<Mutex<Seen>>> {
        let seen = Arc::new(Mutex::new(Seen::default()));
        let into = seen.clone();
        self.follow(move |event| {
            let now = Instant::now();
            let mut seen = lock(&into);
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
                Some("alert") => {
                    let alert = &event["alert"];
                    let id = alert["device"]["id"].as_str().unwrap_or_default();
                    let times = if alert["closed_at"].is_null() {
                        &mut seen.opened
                    } else {
                        &mut seen.closed
                    };
                    times.entry(id.to_owned()).or_default().push(now);
                }
                _ => {}
            }
        })?;
        Ok(seen)
    }

    /// Follows jobs: when the first run of each was shown to run.
    pub fn watch_runs(&self) -> Outcome<Arc<Mutex<HashMap<String, Instant>>>> {
        let seen = Arc::new(Mutex::new(HashMap::new()));
        let into = seen.clone();
        self.follow(move |event| {
            for run in event["runs"].as_array().into_iter().flatten() {
                if run["status"] == "running" {
                    let job = run["job_id"].as_str().unwrap_or_default().to_owned();
                    lock(&into).entry(job).or_insert_with(Instant::now);
                }
            }
        })?;
        Ok(seen)
    }

    /// Opens a page for each device, which stays open while the program runs:
    /// each has a stream of its own, and says again that it is there.
    pub fn open_pages(&self, devices: &[String]) -> Outcome<Arc<Mutex<Vec<Page>>>> {
        let pages = Arc::new(Mutex::new(vec![Page::default(); devices.len()]));
        for (i, device) in devices.iter().enumerate() {
            let (pages, device) = (pages.clone(), device.clone());
            self.follow(move |event| {
                if event["type"] != "samples" || event["device_id"] != *device {
                    return;
                }
                // Those of the past come together, the live ones one by one.
                let samples = event["samples"].as_array().map_or(&[][..], Vec::as_slice);
                let [sample] = samples else { return };
                let late = now_ms() - sample["at"].as_i64().unwrap_or(0);
                let late = Duration::from_millis(u64::try_from(late).unwrap_or(0));
                let page = &mut lock(&pages)[i];
                page.samples += 1;
                page.late = page.late.max(late);
            })?;
        }
        let (admin, devices) = (self.clone(), devices.to_vec());
        std::thread::spawn(move || {
            let mut replay = true;
            loop {
                for device in &devices {
                    let path = format!("/rmm/devices/{device}/watch");
                    let body = json!({ "fast": false, "replay": replay });
                    if let Err(e) = admin.send("POST", &path, &body) {
                        println!("     {e}");
                    }
                }
                replay = false;
                std::thread::sleep(Duration::from_secs(10));
            }
        });
        Ok(pages)
    }
}

/// What the event stream said, and when.
#[derive(Default)]
pub struct Seen {
    /// When a device last came online or went offline.
    pub online: HashMap<String, Instant>,
    pub offline: HashMap<String, Instant>,
    /// When a device's alerts opened and closed.
    pub opened: HashMap<String, Vec<Instant>>,
    pub closed: HashMap<String, Vec<Instant>>,
    /// Times the stream began or lost events.
    pub resets: u32,
}

/// The live samples an open device page got.
#[derive(Default, Clone, Copy)]
pub struct Page {
    pub samples: u64,
    /// The longest from being taken to being here.
    pub late: Duration,
}
