// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What a device downloads: the installer, the scripts that run it, and new
//! versions of the agents. Outside `/api`, with no session.

use axum::{
    Router,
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
    files::SETUP,
};
use serde::Deserialize;
use signing::manifest::System;

use crate::{
    Rmm,
    enroll::{is_guess, refusal},
};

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
