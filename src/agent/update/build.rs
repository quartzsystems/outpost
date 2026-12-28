// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Hands the agent signing key's public half to the crate.

use std::{env, error::Error, fs};

fn main() -> Result<(), Box<dyn Error>> {
    let file = "../../packaging/agent-signing-key.pub";
    println!("cargo:rerun-if-changed={file}");
    println!("cargo:rerun-if-env-changed=OUTPOST_AGENT_PUBLIC_KEY");
    // OUTPOST_AGENT_PUBLIC_KEY is for builds whose manifest a throwaway key
    // signs: tests, and CI runs that are not releases.
    let key = match env::var("OUTPOST_AGENT_PUBLIC_KEY") {
        Ok(key) if !key.trim().is_empty() => key,
        // Without a key nothing verifies, so nothing is ever updated.
        _ => fs::read_to_string(file).unwrap_or_default(),
    };
    println!("cargo:rustc-env=OUTPOST_AGENT_KEY={}", key.trim());
    Ok(())
}
