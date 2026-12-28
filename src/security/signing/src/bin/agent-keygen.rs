// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Makes the agent signing key: `cargo run -p signing --bin agent-keygen`.
//!
//! Prints the public key, for `src/packaging/agent-signing-key.pub`, and writes
//! the private key to a file the user names, for the repository secret
//! `AGENT_SIGNING_KEY`. See docs/releasing.md.

use std::{
    error::Error,
    fs::OpenOptions,
    io::{self, Write},
};

fn main() -> Result<(), Box<dyn Error>> {
    let path = match std::env::args().nth(1) {
        Some(p) => p,
        None => {
            eprint!("File to write the private key to: ");
            io::stderr().flush()?;
            let mut line = String::new();
            io::stdin().read_line(&mut line)?;
            line.trim().to_owned()
        }
    };
    if path.is_empty() || path.starts_with('-') {
        return Err("usage: agent-keygen [FILE]".into());
    }

    let key = signing::Key::generate()?;
    let mut options = OpenOptions::new();
    // Never over an existing file: it may be the key in use.
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&path)
        .map_err(|e| format!("cannot create {path}: {e}"))?;
    writeln!(file, "{}", *key.to_base64())?;
    file.sync_all()?;

    eprintln!("The private key is in {path}. Keep it out of the repository.");
    eprintln!("The public key:");
    println!("{}", key.public());
    Ok(())
}
