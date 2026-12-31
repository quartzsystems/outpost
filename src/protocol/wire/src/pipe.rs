// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Between two programs on a device: messages, each after its length.

use std::io::{self, Read, Write};

use prost::Message;
use zeroize::Zeroizing;

use crate::remote::MAX_FRAME_BYTES;

pub fn write(to: &mut impl Write, message: &impl Message) -> io::Result<()> {
    let size = message.encoded_len();
    // It may have been a password.
    let mut bytes = Zeroizing::new(Vec::with_capacity(4 + size));
    bytes.extend(u32::try_from(size).unwrap_or(u32::MAX).to_be_bytes());
    message.encode(&mut *bytes).map_err(io::Error::other)?;
    // In one piece: the other side wakes up once.
    to.write_all(&bytes)?;
    to.flush()
}

/// The next message; an error at the end.
pub fn read<M: Message + Default>(from: &mut impl Read) -> io::Result<M> {
    let mut size = [0; 4];
    from.read_exact(&mut size)?;
    let size = u32::from_be_bytes(size) as usize;
    if size > MAX_FRAME_BYTES + 1024 {
        return Err(io::Error::other("a message that is too long"));
    }
    let mut bytes = Zeroizing::new(vec![0; size]);
    from.read_exact(&mut bytes)?;
    M::decode(bytes.as_slice()).map_err(io::Error::other)
}
