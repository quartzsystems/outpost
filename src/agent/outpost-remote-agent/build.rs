// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Windows Server has Media Foundation only once somebody has added it. The
//! agent starts without it and says so when a session is asked for.
//!
//! On Linux the static agent has the program for desktops inside, which is this
//! very one built for their C library: `OUTPOST_DESKTOP_HELPER` is where.

use std::{env, error::Error, fs, path::Path};

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-changed=build.rs");
    let is = |name: &str, value: &str| env::var(name).is_ok_and(|v| v == value);
    if is("CARGO_CFG_TARGET_OS", "windows") && is("CARGO_CFG_TARGET_ENV", "msvc") {
        println!("cargo::rustc-link-arg-bins=/DELAYLOAD:mfplat.dll");
        println!("cargo::rustc-link-arg-bins=delayimp.lib");
        // Not everything built from here uses it, such as the tests.
        println!("cargo::rustc-link-arg-bins=/IGNORE:4199");
    }

    println!("cargo::rerun-if-env-changed=OUTPOST_DESKTOP_HELPER");
    let source = match env::var("OUTPOST_DESKTOP_HELPER") {
        Ok(path) if !path.is_empty() && is("CARGO_CFG_TARGET_ENV", "musl") => {
            let path = fs::canonicalize(path)?;
            println!("cargo::rerun-if-changed={}", path.display());
            format!("Some(include_bytes!({path:?}))")
        }
        _ => "None".to_owned(),
    };
    fs::write(Path::new(&env::var("OUT_DIR")?).join("desktop.rs"), source)?;
    Ok(())
}
