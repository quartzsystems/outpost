// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What the agent and the viewer share of a remote desktop session: the
//! encrypted [`channel`] between them, [`frames`] cut in parts and put together
//! again, copied [`text`], how fast to send ([`rate`]), and measuring ([`timing`]).
//!
//! Nothing here does any I/O.

pub mod channel;
pub mod frames;
pub mod rate;
pub mod text;
pub mod timing;
