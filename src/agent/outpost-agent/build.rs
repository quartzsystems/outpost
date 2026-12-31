// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Puts `outpost-tray`, built for the same system, into the agent:
//! `OUTPOST_TRAY` is where it is. Without it the agent takes the one beside
//! itself, as after `cargo build`.

use std::{env, error::Error, fs, path::Path};

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-env-changed=OUTPOST_TRAY");
    let source = match env::var("OUTPOST_TRAY") {
        Ok(path) if !path.is_empty() => {
            let path = fs::canonicalize(path)?;
            println!("cargo::rerun-if-changed={}", path.display());
            format!("Some(include_bytes!({path:?}))")
        }
        _ => "None".to_owned(),
    };
    fs::write(Path::new(&env::var("OUT_DIR")?).join("tray.rs"), source)?;
    Ok(())
}
