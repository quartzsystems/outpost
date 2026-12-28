// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Writes or checks the manifest of a directory of agent binaries.
//!
//! ```text
//! agent-manifest sign DIR VERSION    key in the environment: AGENT_SIGNING_KEY
//! agent-manifest verify DIR KEYFILE  KEYFILE holds the public key
//! ```
//!
//! `sign` lists every known binary it finds in DIR and fails if there is none.

use std::{error::Error, fs, path::Path};

use signing::{
    Key, PublicKey,
    manifest::{
        Binary, MANIFEST_FILE, Manifest, PROGRAMS, SIGNATURE_FILE, System, Version, file_name, sign,
    },
    sha256_hex,
};

type Outcome = Result<(), Box<dyn Error>>;

fn main() -> Outcome {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["sign", dir, version] => write(Path::new(dir), version),
        ["verify", dir, key] => check(Path::new(dir), Path::new(key)),
        _ => Err("usage: agent-manifest sign DIR VERSION | verify DIR KEYFILE".into()),
    }
}

fn write(dir: &Path, version: &str) -> Outcome {
    version.parse::<Version>()?;
    let secret = std::env::var("AGENT_SIGNING_KEY").map_err(|_| "AGENT_SIGNING_KEY is not set")?;
    let key = Key::from_base64(&secret)?;
    let mut binaries = Vec::new();
    for system in System::ALL {
        for program in PROGRAMS {
            let file = file_name(program, system);
            let path = dir.join(&file);
            if !path.exists() {
                continue;
            }
            let bytes = fs::read(&path)?;
            binaries.push(Binary {
                program: program.to_owned(),
                system,
                arch: system.arch().to_owned(),
                version: version.to_owned(),
                file,
                size: bytes.len() as u64,
                sha256: sha256_hex(&bytes),
            });
        }
    }
    if binaries.is_empty() {
        return Err(format!("no agent binaries in {}", dir.display()).into());
    }
    let count = binaries.len();
    let json = Manifest {
        version: version.to_owned(),
        binaries,
    }
    .to_json()?;
    fs::write(dir.join(SIGNATURE_FILE), sign(&json, &key))?;
    fs::write(dir.join(MANIFEST_FILE), json)?;
    println!("signed {count} binaries with {}", key.public());
    Ok(())
}

fn check(dir: &Path, key: &Path) -> Outcome {
    let key = PublicKey::from_base64(&fs::read_to_string(key)?)?;
    let json = fs::read(dir.join(MANIFEST_FILE))?;
    let signature = fs::read_to_string(dir.join(SIGNATURE_FILE))?;
    let manifest = Manifest::verify(&json, &signature, &key)?;
    for b in &manifest.binaries {
        if !b.matches(&fs::read(dir.join(&b.file))?) {
            return Err(format!("{} differs from the manifest", b.file).into());
        }
    }
    println!(
        "{} binaries of version {} match the manifest",
        manifest.binaries.len(),
        manifest.version
    );
    Ok(())
}
