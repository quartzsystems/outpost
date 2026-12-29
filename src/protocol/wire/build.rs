// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Generates the messages from `proto/*.proto`, with a compiler written in
//! Rust so that build hosts need no `protoc`.

use std::error::Error;

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-changed=proto");
    let files = protox::compile(["proto/agent.proto", "proto/remote.proto"], ["proto"])?;
    // Pictures are handed on without being copied.
    prost_build::Config::new()
        .bytes([
            ".outpost.remote.v1.FramePart.data",
            ".outpost.remote.v1.ClipboardPart.data",
            ".outpost.remote.v1.BlobPart.data",
            ".outpost.remote.v1.FilePiece.data",
            ".outpost.remote.v1.SoundPart.data",
        ])
        // Nobody writes a password into a log: see its Debug in src/remote.rs.
        .skip_debug([".outpost.remote.v1.StoreCredentials"])
        .compile_fds(files)?;
    Ok(())
}
