// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The programs a server has for devices and technicians: the agents, their
//! installer and the viewer. They come with the server
//! (`/usr/share/outpost/agents`): it serves those of its own version and
//! vouches for none of them, since their manifest is signed elsewhere.

use std::{collections::HashMap, io, path::Path, sync::Arc};

use axum::{
    body::Body,
    http::header,
    response::{IntoResponse, Response},
};
use signing::manifest::{MANIFEST_FILE, Manifest, SIGNATURE_FILE, System};
use tokio_util::io::ReaderStream;

pub const SETUP: &str = "outpost-setup";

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

    pub fn setup_hash(&self, system: System) -> Option<&str> {
        self.0.as_ref()?.setup.get(&system).map(String::as_str)
    }

    /// Whether there is a file of this name.
    pub fn has(&self, name: &str) -> bool {
        self.0.as_ref().is_some_and(|i| i.files.contains_key(name))
    }

    /// Answers with a file. `None` if there is none of that name.
    pub async fn send(&self, name: &str) -> Option<io::Result<Response>> {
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
