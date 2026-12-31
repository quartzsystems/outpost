// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The viewers this server has for technicians, by what they run on.

use axum::{
    extract::{Path, State},
    http::{HeaderValue, header},
    response::Response,
};
use http::{ApiError, ApiResult, files::AgentFiles};
use serde::Serialize;
use signing::manifest::{System, Version, file_name};
use utoipa::ToSchema;

use crate::Remote;

const VIEWER: &str = "outpost-viewer";

/// How a viewer comes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum ViewerFormat {
    /// One file, which puts itself in its place when it is opened.
    File,
    /// For Debian, Ubuntu and what is made from them.
    Deb,
    /// For Fedora, Red Hat Enterprise Linux and what is made from them.
    Rpm,
    /// To be dragged to Applications.
    Dmg,
}

struct Offer {
    /// The last part of its address.
    which: &'static str,
    system: System,
    format: ViewerFormat,
    /// What the manifest calls it.
    program: &'static str,
    /// What it is saved as.
    saved: &'static str,
}

const ALL: [Offer; 5] = [
    Offer {
        which: "windows",
        system: System::Windows,
        format: ViewerFormat::File,
        program: VIEWER,
        saved: "outpost-viewer.exe",
    },
    Offer {
        which: "macos",
        system: System::Macos,
        format: ViewerFormat::Dmg,
        program: "outpost-viewer-dmg",
        saved: "Outpost Viewer.dmg",
    },
    Offer {
        which: "linux.deb",
        system: System::Linux,
        format: ViewerFormat::Deb,
        program: "outpost-viewer-deb",
        saved: "outpost-viewer.deb",
    },
    Offer {
        which: "linux.rpm",
        system: System::Linux,
        format: ViewerFormat::Rpm,
        program: "outpost-viewer-rpm",
        saved: "outpost-viewer.rpm",
    },
    Offer {
        which: "linux",
        system: System::Linux,
        format: ViewerFormat::File,
        program: VIEWER,
        saved: "outpost-viewer",
    },
];

/// A viewer to download from this server.
#[derive(Debug, Serialize, ToSchema)]
pub struct ViewerDownload {
    /// `windows`, `macos` or `linux`.
    pub system: &'static str,
    pub format: ViewerFormat,
    /// Its address on this server, without a session.
    pub path: String,
}

fn has(files: &AgentFiles, offer: &Offer) -> bool {
    files.has(&file_name(offer.program, offer.system))
}

/// Those that this server has.
pub fn offered(files: &AgentFiles) -> Vec<ViewerDownload> {
    let there = ALL.iter().filter(|offer| has(files, offer));
    there
        .map(|offer| ViewerDownload {
            system: offer.system.as_str(),
            format: offer.format,
            path: format!("/download/viewer/{}", offer.which),
        })
        .collect()
}

/// The version of the viewer this server has for a system, if it is newer.
pub fn newer(files: &AgentFiles, version: &str, system: &str) -> Option<String> {
    let system = match system {
        "" => System::Windows,
        system => system.parse().ok()?,
    };
    let mut for_it = ALL.iter().filter(|offer| offer.system == system);
    for_it.any(|offer| has(files, offer)).then_some(())?;
    let offered = files.version()?;
    let newer = offered.parse::<Version>().ok()? > version.parse().ok()?;
    newer.then(|| offered.to_owned())
}

/// Nothing in them is secret.
pub async fn download(
    State(remote): State<Remote>,
    Path(which): Path<String>,
) -> ApiResult<Response> {
    let none = || ApiError::not_found("This server has no such viewer to download.");
    let offer = ALL.iter().find(|o| o.which == which).ok_or_else(none)?;
    let mut response = remote
        .files
        .send(&file_name(offer.program, offer.system))
        .await
        .ok_or_else(none)?
        .map_err(ApiError::internal)?;
    let named = format!("attachment; filename=\"{}\"", offer.saved);
    let named = HeaderValue::try_from(named).map_err(ApiError::internal)?;
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_DISPOSITION, named);
    Ok(response)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use signing::manifest::{Binary, MANIFEST_FILE, Manifest, SIGNATURE_FILE};

    use super::*;

    /// A server with these.
    fn files(all: &[(&str, System)]) -> AgentFiles {
        let dir = tempfile::tempdir().unwrap();
        let binaries = all.iter().map(|(program, system)| {
            let file = file_name(program, *system);
            std::fs::write(dir.path().join(&file), "x").unwrap();
            Binary {
                program: (*program).to_owned(),
                system: *system,
                arch: system.arch().to_owned(),
                version: "0.2.0".to_owned(),
                file,
                size: 1,
                sha256: "0".repeat(64),
            }
        });
        let manifest = Manifest {
            version: "0.2.0".to_owned(),
            binaries: binaries.collect(),
        };
        std::fs::write(dir.path().join(MANIFEST_FILE), manifest.to_json().unwrap()).unwrap();
        std::fs::write(dir.path().join(SIGNATURE_FILE), "").unwrap();
        AgentFiles::load(dir.path()).unwrap().unwrap()
    }

    #[test]
    fn a_viewer_is_told_of_a_newer_one_for_its_own_system() {
        let files = files(&[
            (VIEWER, System::Windows),
            ("outpost-viewer-deb", System::Linux),
        ]);
        let newer = |version, system| newer(&files, version, system).is_some();
        // The first viewers did not say, and ran on Windows.
        assert!(newer("0.1.0", "") && newer("0.1.0", "windows") && newer("0.1.9", "linux"));
        assert!(!newer("0.2.0", "windows") && !newer("0.3.0", ""));
        assert!(!newer("0.1.0", "macos") && !newer("0.1.0", "beos"));
        let paths: Vec<_> = offered(&files).into_iter().map(|v| v.path).collect();
        assert_eq!(
            paths,
            ["/download/viewer/windows", "/download/viewer/linux.deb"]
        );
        assert!(offered(&AgentFiles::default()).is_empty());
    }
}
