// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! `outpost-remote-agent`: the agent behind remote desktop.

use std::process::ExitCode;

fn main() -> ExitCode {
    agent::Agent {
        service: service::REMOTE_AGENT,
        role: signing::Role::Remote,
        facts: None,
        monitor: None,
        commands: &[],
        sessions: Some(outpost_remote_agent::sessions),
        is_outside: true,
        helper: Some(outpost_remote_agent::helper::main),
    }
    .main()
}
