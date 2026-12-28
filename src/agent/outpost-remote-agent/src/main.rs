// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! `outpost-remote-agent`: the agent behind remote desktop. So far it only
//! stays connected and keeps itself up to date.

use std::process::ExitCode;

fn main() -> ExitCode {
    agent::Agent {
        service: service::REMOTE_AGENT,
        role: signing::Role::Remote,
        facts: None,
        monitor: None,
        commands: &[],
    }
    .main()
}
