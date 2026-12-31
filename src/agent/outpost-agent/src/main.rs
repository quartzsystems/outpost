// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! `outpost-agent`: the agent behind monitoring and management. It tells the
//! server what the device is, who uses it and how it is doing, runs tasks and opens terminals, and has the icon in the tray shown.

mod communicator;

use std::process::ExitCode;

fn main() -> ExitCode {
    agent::Agent {
        service: service::AGENT,
        role: signing::Role::Rmm,
        facts: Some(facts::look),
        monitor: Some(monitor::monitor),
        commands: &[
            tasks::tasks,
            terminals::terminals,
            agent::uninstall,
            communicator::communicator,
        ],
        sessions: None,
        is_outside: false,
        helper: None,
    }
    .main()
}
