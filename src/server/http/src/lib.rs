// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What `api`, `rmm` and `remote` share as HTTP servers: problem+json errors,
//! extractors that reject with them, the signed-in session a handler reads,
//! the client's address, the rate limits, sending e-mail, the keys that sign
//! what devices are told, and the programs they download.

pub mod agents;
pub mod client_ip;
pub mod commands;
pub mod devices;
pub mod error;
pub mod extract;
pub mod files;
pub mod mailer;
pub mod policies;
pub mod rate_limit;
pub mod session;

pub use client_ip::ClientIp;
pub use error::{ApiError, ApiResult, PlacedProblem, Problem};
pub use session::CurrentSession;
