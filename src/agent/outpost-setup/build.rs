// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Puts the two agents into the installer, and has Windows ask for an
//! administrator before it starts.

use std::{env, error::Error, fs, path::Path};

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=OUTPOST_SETUP_AGENTS");

    // The directory with the agents built for the same system. Without it the
    // installer takes them from beside itself, as after `cargo build`.
    let out = Path::new(&env::var("OUT_DIR")?).join("agents.rs");
    let source = match env::var("OUTPOST_SETUP_AGENTS") {
        Ok(dir) if !dir.is_empty() => {
            let windows = env::var("CARGO_CFG_WINDOWS").is_ok();
            let file = |name: &str| {
                let name = format!("{name}{}", if windows { ".exe" } else { "" });
                let path = fs::canonicalize(Path::new(&dir).join(name))?;
                println!("cargo:rerun-if-changed={}", path.display());
                Ok::<_, std::io::Error>(path)
            };
            format!(
                "Some([include_bytes!({:?}), include_bytes!({:?})])",
                file("outpost-agent")?,
                file("outpost-remote-agent")?
            )
        }
        _ => "None".to_owned(),
    };
    fs::write(out, source)?;

    if env::var("CARGO_CFG_WINDOWS").is_ok() {
        use embed_manifest::{embed_manifest, manifest::ExecutionLevel, new_manifest};
        embed_manifest(
            new_manifest("Outpost.Setup")
                .requested_execution_level(ExecutionLevel::RequireAdministrator),
        )?;
    }
    Ok(())
}
