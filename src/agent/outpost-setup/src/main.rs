// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! `outpost-setup`: installs, enrolls and uninstalls the agents.

use std::process::ExitCode;

fn main() -> ExitCode {
    setup::main()
}
