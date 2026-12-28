// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What an agent accepts as an update, from a server that offers all sorts.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::HashMap;

use signing::{
    Key,
    manifest::{Binary, MANIFEST_FILE, Manifest, SIGNATURE_FILE, System, Version, file_name, sign},
    sha256_hex,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use update::{Error, Updater};

const PROGRAM: &str = "outpost-agent";
const NEW: &[u8] = b"the new agent";

/// Serves files under `/download/agent/`.
async fn serve(files: HashMap<String, Vec<u8>>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(stream.read_u8().await.unwrap());
            }
            let request = String::from_utf8(request).unwrap();
            let path = request.split(' ').nth(1).unwrap();
            let file = path.strip_prefix("/download/agent/").unwrap();
            let (status, body) = match files.get(file) {
                Some(body) => ("200 OK", body.clone()),
                None => ("404 Not Found", Vec::new()),
            };
            let head = format!(
                "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(head.as_bytes()).await.unwrap();
            stream.write_all(&body).await.unwrap();
        }
    });
    url
}

/// The files of a server that offers `version`, signed with `key`.
fn offer(key: &Key, version: &str) -> HashMap<String, Vec<u8>> {
    let file = file_name(PROGRAM, System::Linux);
    let json = Manifest {
        version: version.into(),
        binaries: vec![Binary {
            program: PROGRAM.into(),
            system: System::Linux,
            arch: System::Linux.arch().into(),
            version: version.into(),
            file: file.clone(),
            size: NEW.len() as u64,
            sha256: sha256_hex(NEW),
        }],
    }
    .to_json()
    .unwrap();
    HashMap::from([
        (SIGNATURE_FILE.into(), sign(&json, key).into_bytes()),
        (MANIFEST_FILE.into(), json),
        (file, NEW.to_vec()),
    ])
}

async fn fetch(key: &Key, files: HashMap<String, Vec<u8>>) -> Result<(Version, Vec<u8>), Error> {
    let dir = tempfile::tempdir().unwrap();
    let to = dir.path().join("agent.new");
    let updater = Updater {
        program: PROGRAM,
        system: System::Linux,
        version: Version(1, 0, 0),
        key: Some(key.public()),
    };
    let result = updater.fetch(&serve(files).await, &to).await;
    match result {
        Ok(version) => Ok((version, std::fs::read(&to).unwrap())),
        Err(e) => {
            assert!(!to.exists(), "nothing is left of a refused update");
            Err(e)
        }
    }
}

#[tokio::test]
async fn a_newer_signed_version_is_fetched() {
    let key = Key::generate().unwrap();
    let (version, bytes) = fetch(&key, offer(&key, "1.0.1")).await.unwrap();
    assert_eq!(version, Version(1, 0, 1));
    assert_eq!(bytes, NEW);
}

#[tokio::test]
async fn everything_else_is_refused() {
    let key = Key::generate().unwrap();
    let file = file_name(PROGRAM, System::Linux);
    let refused = |files| async {
        match fetch(&key, files).await {
            Err(Error::Refused(reason)) => reason,
            other => panic!("{other:?}"),
        }
    };

    // Signed by someone else, or changed since.
    let other = Key::generate().unwrap();
    assert!(refused(offer(&other, "2.0.0")).await.contains("signature"));
    let mut files = offer(&key, "2.0.0");
    let json = files.get_mut(MANIFEST_FILE).unwrap();
    let text = String::from_utf8(json.clone()).unwrap();
    *json = text.replace("2.0.0", "3.0.0").into_bytes();
    assert!(refused(files).await.contains("signature"));

    // Older, or the same.
    for version in ["0.9.9", "1.0.0"] {
        assert!(refused(offer(&key, version)).await.contains("not newer"));
    }

    // Not the file that was signed for: changed, longer, shorter.
    for wrong in [&b"the bad agent"[..], b"the new agent!", b"the new"] {
        let mut files = offer(&key, "2.0.0");
        files.insert(file.clone(), wrong.to_vec());
        assert!(refused(files).await.contains("not the file"));
    }

    // For other systems only.
    let mut manifest = Manifest::parse(&offer(&key, "2.0.0")[MANIFEST_FILE]).unwrap();
    manifest.binaries[0].system = System::Windows;
    let json = manifest.to_json().unwrap();
    let files = HashMap::from([
        (SIGNATURE_FILE.into(), sign(&json, &key).into_bytes()),
        (MANIFEST_FILE.into(), json),
    ]);
    assert!(refused(files).await.contains("no outpost-agent"));
}

#[tokio::test]
async fn a_server_with_nothing_to_offer_is_asked_again_later() {
    let key = Key::generate().unwrap();
    let result = fetch(&key, HashMap::new()).await;
    assert!(matches!(result, Err(Error::Later(_))), "{result:?}");
    let mut files = offer(&key, "2.0.0");
    files.remove(&file_name(PROGRAM, System::Linux));
    let result = fetch(&key, files).await;
    assert!(matches!(result, Err(Error::Later(_))), "{result:?}");
}
