// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Opus, as RFC 6716 has it.

use ropus::{Application, Bitrate, Channels, DecodeMode, Decoder, Encoder};

use crate::{Error, PIECE, RATE};

/// No packet of 20 ms is larger.
const LARGEST: usize = 1275;

pub struct Packer(Encoder);

impl Packer {
    pub fn new(bits_per_second: u32) -> Result<Self, Error> {
        // Without the parts of it that are for speech over bad lines: they
        // take 4 ms more.
        let how = Application::RestrictedLowDelay;
        let encoder = Encoder::builder(RATE, Channels::Stereo, how)
            .bitrate(Bitrate::Bits(bits_per_second))
            .build();
        encoder.map(Self).map_err(|e| Error(e.to_string()))
    }

    pub fn set_rate(&mut self, bits_per_second: u32) -> Result<(), Error> {
        let set = self.0.set_bitrate(Bitrate::Bits(bits_per_second));
        set.map_err(|e| Error(e.to_string()))
    }

    /// Of a piece's samples.
    pub fn pack(&mut self, samples: &[i16]) -> Result<Vec<u8>, Error> {
        let mut packet = vec![0; LARGEST];
        let size = self.0.encode(samples, &mut packet);
        packet.truncate(size.map_err(|e| Error(e.to_string()))?);
        Ok(packet)
    }
}

pub struct Unpacker(Decoder);

impl Unpacker {
    pub fn new() -> Result<Self, Error> {
        let decoder = Decoder::new(RATE, Channels::Stereo);
        decoder.map(Self).map_err(|e| Error(e.to_string()))
    }

    /// A piece's samples. With no packet, something that hides that one is
    /// missing.
    pub fn unpack(&mut self, packet: &[u8]) -> Result<Vec<i16>, Error> {
        let mut samples = vec![0; PIECE];
        let count = self.0.decode(packet, &mut samples, DecodeMode::Normal);
        match count {
            Ok(count) if count * 2 == PIECE => Ok(samples),
            Ok(_) => Err(Error("a piece of another length".into())),
            Err(e) => Err(Error(e.to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::cast_precision_loss)]

    use super::*;
    use crate::tone;

    #[test]
    fn a_tone_is_the_same_tone_after_it() {
        let (mut packer, mut unpacker) = (Packer::new(128_000).unwrap(), Unpacker::new().unwrap());
        let mut heard = Vec::new();
        for i in 0..50 {
            let packet = packer.pack(&tone(i * PIECE / 2)).unwrap();
            assert!(packet.len() < 500, "{}", packet.len());
            heard.extend(unpacker.unpack(&packet).unwrap());
        }
        // 2.5 ms late, as this codec is.
        let late = 120 * 2;
        let from = 10 * PIECE;
        let (mut signal, mut noise) = (0.0, 0.0);
        for i in from..heard.len() - late {
            let there = f64::from(tone(i / 2 / 960 * 960)[i % PIECE]);
            signal += there * there;
            noise += (there - f64::from(heard[i + late])).powi(2);
        }
        assert!(signal / noise > 100.0, "{}", signal / noise);
    }

    #[test]
    fn what_is_no_packet_is_refused_or_hidden() {
        let mut unpacker = Unpacker::new().unwrap();
        assert_eq!(unpacker.unpack(&[]).unwrap().len(), PIECE);
        for i in 0..2000_u32 {
            let odd: Vec<u8> = (0..i % 90).map(|k| (i * 31 + k * 17) as u8).collect();
            if let Ok(samples) = unpacker.unpack(&odd) {
                assert_eq!(samples.len(), PIECE);
            }
        }
    }
}
