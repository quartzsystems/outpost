// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What a device downloads: the installer, the scripts that run it, and new
//! versions of the agents. Outside `/api`, with no session.
//!
//! The files come with the server (`/usr/share/outpost/agents`): it serves the
//! agents of its own version and vouches for none of them, since their
//! manifest is signed elsewhere.

use std::{collections::HashMap, io, path::Path, sync::Arc};

use axum::{
    Router,
    body::Body,
    extract::{FromRef, State},
    http::{HeaderName, header},
    response::{IntoResponse, Response},
    routing::get,
};
use db::enrollment::Refusal;
use http::{
    ApiError, ApiResult, ClientIp,
    agents::agent_url,
    extract::{Path as PathParam, Query},
};
use serde::Deserialize;
use signing::manifest::{MANIFEST_FILE, Manifest, SIGNATURE_FILE, System};
use tokio_util::io::ReaderStream;

use crate::{
    Rmm,
    enroll::{is_guess, refusal},
};

const SETUP: &str = "outpost-setup";

/// The agents this server has to offer. Cheap to clone.
#[derive(Clone, Default)]
pub struct AgentFiles(Option<Arc<Inner>>);

struct Inner {
    version: String,
    /// The installers' SHA-256.
    setup: HashMap<System, String>,
    /// Every file by name, with its path and size.
    files: HashMap<String, (std::path::PathBuf, u64)>,
}

impl AgentFiles {
    /// Reads the manifest in `dir` and checks that the files it names are
    /// there. `None` if there is no manifest: a server without agents.
    pub fn load(dir: &Path) -> io::Result<Option<Self>> {
        let json = match std::fs::read(dir.join(MANIFEST_FILE)) {
            Ok(json) => json,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let manifest = Manifest::parse(&json).map_err(io::Error::other)?;
        let mut files = HashMap::new();
        let mut setup = HashMap::new();
        let names = [MANIFEST_FILE, SIGNATURE_FILE].map(|n| (n, None));
        let binaries = manifest.binaries.iter().map(|b| (b.file.as_str(), Some(b)));
        for (name, binary) in names.into_iter().chain(binaries) {
            let path = dir.join(name);
            let size = std::fs::metadata(&path)
                .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.display())))?
                .len();
            if let Some(b) = binary {
                let hexadecimal =
                    b.sha256.len() == 64 && b.sha256.bytes().all(|c| c.is_ascii_hexdigit());
                if size != b.size || !hexadecimal {
                    return Err(io::Error::other(format!(
                        "{} is not the file its manifest describes",
                        path.display()
                    )));
                }
                if b.program == SETUP && b.arch == b.system.arch() {
                    setup.insert(b.system, b.sha256.clone());
                }
            }
            files.insert(name.to_owned(), (path, size));
        }
        Ok(Some(Self(Some(Arc::new(Inner {
            version: manifest.version,
            setup,
            files,
        })))))
    }

    /// The version on offer.
    pub fn version(&self) -> Option<&str> {
        self.0.as_ref().map(|i| i.version.as_str())
    }

    fn setup_hash(&self, system: System) -> Option<&str> {
        self.0.as_ref()?.setup.get(&system).map(String::as_str)
    }

    /// Answers with a file. `None` if there is none of that name.
    async fn send(&self, name: &str) -> Option<io::Result<Response>> {
        let (path, size) = self.0.as_ref()?.files.get(name)?;
        let file = tokio::fs::File::open(path).await;
        Some(file.map(|file| {
            (
                [
                    (header::CONTENT_TYPE, "application/octet-stream".to_owned()),
                    (header::CONTENT_LENGTH, size.to_string()),
                    (header::CACHE_CONTROL, "no-store".to_owned()),
                ],
                Body::from_stream(ReaderStream::with_capacity(file, 64 * 1024)),
            )
                .into_response()
        }))
    }
}

/// The routes, to be mounted at the root.
pub fn downloads<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    Rmm: FromRef<S>,
{
    Router::new()
        .route("/install/windows.ps1", get(windows_script))
        .route("/install/unix.sh", get(unix_script))
        .route("/download/outpost-setup/{system}", get(setup))
        .route("/download/agent/{file}", get(agent))
}

#[derive(Deserialize)]
struct Token {
    #[serde(default)]
    token: String,
}

fn no_agents() -> ApiError {
    ApiError::not_found("This server has no agents to install.")
}

impl Rmm {
    /// The address for agents, if the token may be used.
    async fn installable(&self, ip: Option<std::net::IpAddr>, token: &str) -> ApiResult<String> {
        self.token_failures
            .check(ip)
            .map_err(ApiError::rate_limited)?;
        let mut conn = self.pool.acquire().await.map_err(ApiError::internal)?;
        let hash = authn::hash_session_token(token);
        if let Err(e) = db::enrollment::usable(&mut conn, &hash, false).await {
            if is_guess(&e) {
                self.token_failures.failed(ip);
            }
            if let Refusal::Db(e) = &e {
                tracing::error!(error = %e, "checking an enrollment token failed");
            }
            return Err(refusal(e));
        }
        let site_url = db::settings::branding(&mut *conn).await?.site_url;
        let url = agent_url(site_url.as_deref()).ok_or_else(|| {
            ApiError::conflict(
                "site_url_required",
                "This Outpost server has no https:// site URL any more.",
            )
        })?;
        Ok(url.to_owned())
    }
}

/// `outpost-setup` under the name that tells it where the device belongs.
async fn setup(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    PathParam(system): PathParam<String>,
    Query(Token { token }): Query<Token>,
) -> ApiResult<Response> {
    let system: System = system
        .parse()
        .map_err(|()| ApiError::not_found("There are no agents for this system."))?;
    let url = rmm.installable(ip, &token).await?;
    let host = signing::host_of(&url).unwrap_or_default().replace(':', "_");
    let file = signing::manifest::file_name(SETUP, system);
    let mut response = rmm
        .files
        .send(&file)
        .await
        .ok_or_else(no_agents)?
        .map_err(ApiError::internal)?;
    let extension = if system == System::Windows {
        ".exe"
    } else {
        ""
    };
    let name = format!("attachment; filename=\"{SETUP}--{host}--{token}{extension}\"");
    response.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        name.parse().map_err(ApiError::internal)?,
    );
    Ok(response)
}

/// The manifest, its signature and the agents it lists. Nothing here is
/// secret, and an agent trusts only the signature.
async fn agent(State(rmm): State<Rmm>, PathParam(file): PathParam<String>) -> ApiResult<Response> {
    rmm.files
        .send(&file)
        .await
        .ok_or_else(|| ApiError::not_found("There is no such file."))?
        .map_err(ApiError::internal)
}

const WINDOWS_SCRIPT: &str = include_str!("../../../packaging/agents/windows.ps1");
const UNIX_SCRIPT: &str = include_str!("../../../packaging/agents/unix.sh");

fn script(text: String) -> Response {
    let headers: [(HeaderName, &str); 2] = [
        (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
        (header::CACHE_CONTROL, "no-store"),
    ];
    (headers, text).into_response()
}

/// Whoever runs a script sees only what it prints, so a refusal is a script
/// as well. Our own words, which hold nothing a shell would act on.
fn refused(e: &ApiError, script_that_fails: impl Fn(&str) -> String) -> Response {
    let words: String = e
        .detail()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || " .,:;/()-".contains(*c))
        .collect();
    script(script_that_fails(&words))
}

async fn windows_script(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    Query(Token { token }): Query<Token>,
) -> Response {
    let ready = rmm.installable(ip, &token).await.and_then(|url| {
        let hash = rmm
            .files
            .setup_hash(System::Windows)
            .ok_or_else(no_agents)?;
        Ok(WINDOWS_SCRIPT
            .replace("@URL@", &url)
            .replace("@TOKEN@", &token)
            .replace("@SHA256_WINDOWS@", hash))
    });
    match ready {
        Ok(text) => script(text),
        Err(e) => refused(&e, |why| format!("throw 'Outpost: {why}'\n")),
    }
}

async fn unix_script(
    State(rmm): State<Rmm>,
    ClientIp(ip): ClientIp,
    Query(Token { token }): Query<Token>,
) -> Response {
    let ready = rmm.installable(ip, &token).await.and_then(|url| {
        let hash = |system| rmm.files.setup_hash(system);
        let (linux, macos) = (hash(System::Linux), hash(System::Macos));
        if linux.or(macos).is_none() {
            return Err(no_agents());
        }
        // Without one of them, its download is what fails.
        Ok(UNIX_SCRIPT
            .replace("@URL@", &url)
            .replace("@TOKEN@", &token)
            .replace("@SHA256_LINUX@", linux.unwrap_or_default())
            .replace("@SHA256_MACOS@", macos.unwrap_or_default()))
    });
    match ready {
        Ok(text) => script(text),
        Err(e) => refused(&e, |why| {
            format!("#!/bin/sh\necho 'outpost: {why}' >&2\nexit 1\n")
        }),
    }
}
