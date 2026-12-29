// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What the agent and the viewer share of a remote desktop session: the
//! encrypted [`channel`] between them and what each says through it ([`line`]),
//! [`frames`] cut in parts and put together again, copied [`text`], pictures
//! and pages that travel whole ([`blob`]), what travels
//! behind the pictures ([`bulk`]), how fast to send ([`rate`]), and measuring
//! ([`timing`]).
//!
//! Nothing here does any I/O.

pub mod blob;
pub mod bulk;
pub mod channel;
pub mod frames;
pub mod line;
pub mod rate;
pub mod text;
pub mod timing;
